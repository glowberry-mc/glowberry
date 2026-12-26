//! A fox's turn. It makes up its mind on the ticks it plans on, and whatever
//! it is doing says where it goes on the rest.
use super::*;
use crate::{
    entity::mob::{block_at, navigation::Errand},
    game::{effects::Living, food},
};
use glowberry_data::{
    Aabb, BlockState, block as blocks,
    property::{AGE, BERRIES},
};
use hostile::{attackable, melee_reach, sees};
use vanilla::{
    companions::owner,
    fox::{self, Act, Mind, act, begin, count_down, has, mind, mind_mut, show, waited},
};
use wander::walk;

#[cfg(test)]
mod tests;

/// No fox covers more ground than this in a tick unless it runs from something.
#[cfg(test)]
const RUN: f64 = 0.46;

/// Goal updates spent crouching, stuck in the snow and between looks for
/// shelter, and the most it stays awake for once all is quiet.
const CROUCH: u8 = 13;
const STUCK: u8 = 20;
const SHELTER: u8 = 100;
const DROWSE: u32 = 70;

const FLEE_PACES: [f32; 2] = [1.6, 1.4];
const SHY: f64 = 16.;
/// Whom it runs from, and how near they get first.
const FEARED: [&str; 2] = ["minecraft:wolf", "minecraft:polar_bear"];
const WARY: f64 = 8.;

const STALKED: [&str; 2] = ["minecraft:chicken", "minecraft:rabbit"];
const FISHED: [&str; 3] = [
    "minecraft:cod",
    "minecraft:salmon",
    "minecraft:tropical_fish",
];
const POUNCE: f64 = 6.;
const STALK_PACE: f64 = 1.5;
const CHASE_PACE: f64 = 1.2;
/// Goal updates before it forgets about prey it can't see.
const LOST: u8 = 30;
/// Ticks between bites, and between looks for a way to its prey.
const BITE: u8 = 20;
const REACH: f64 = 0.828_285_648_512_600_4;

const ERRAND_PACE: f32 = 1.2;
const PLANTS: i32 = 12;
const PICKING: u8 = 40;
/// How far off it looks at a player.
const GAZE: f64 = 24.;
const NOSE_FOR_FOOD: f64 = 8.;

const TASTING: u16 = 560;
const MEAL: u16 = 600;
const CHEWS: u8 = 45;

fn edible(stack: &ItemStack) -> bool {
    food::meal(stack).is_some_and(|meal| meal.food.is_some())
}

/// Drops whatever it was doing for something else.
fn turns_to(mob: &mut Mob, next: Act, updates: u8) {
    let old = act(mob);
    if old != next {
        let shown = !fox::DEFENDING;
        show(mob, shown, false);
        mob.set_aggressive(next == Act::Chase);
        if next != Act::Idle || old == Act::Flee {
            mob.reset_navigation();
        }
        if let Some(mind) = mob.data_mut::<Mind>() {
            mind.plant = None;
            mind.pitch = 0.;
            (mind.tries, mind.waited, mind.cooldown) = (0, 0, 0);
        }
    }
    begin(mob, next, updates);
}

fn ripe(state: BlockState) -> bool {
    match state.block() {
        b if b == blocks::SWEET_BERRY_BUSH.block() => state.get(AGE).is_some_and(|age| age >= 2),
        _ => state.get(BERRIES) == Some(true),
    }
}

/// Looks at something without going anywhere.
fn watch(mob: &Mob, target: Option<Target>) -> Target {
    Target {
        pursuit: Some(Pursuit::Hold),
        ..target.unwrap_or_else(|| walk(mob, 1.))
    }
}

impl Game {
    pub(crate) fn fox_goal(&mut self, slot: Slot, target: Option<Target>) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. {
            return None;
        }
        let company = self.players.iter().any(|p| {
            p.game_mode != GameMode::Spectator && distance_squared(p.position, mob.pos) < 32. * 32.
        });
        fox::lonely(mob, company);
        if mob.ticks == 0 {
            mob.state[fox::DROWSE] = self.rng.below(DROWSE) as u8;
            mob.state[fox::SHELTER] = SHELTER / 2;
        }
        self.fox_chews(slot);
        self.fox_keeps_after(slot);
        let mob = self.entities.mob_mut(slot);
        // It sees a leap or a fight through before it takes fright.
        if matches!(act(mob), Act::Pounce | Act::Stuck) {
            let fright = mob.take_fright();
            let fright = fright.max(mind(mob).map_or(0, |mind| mind.fright.saturating_sub(1)));
            if fright > 0 {
                mind_mut(mob).fright = fright;
            }
        } else if has(mob, fox::DEFENDING) {
            mob.take_fright();
        } else if let Some(mind) = mob.data_mut::<Mind>().filter(|mind| mind.fright > 0) {
            let fright = std::mem::take(&mut mind.fright);
            mob.frighten(fright);
        }
        fox::set_patience(mob, fox::patience(mob).saturating_sub(1));
        if mob.goal_update() {
            let napped = act(mob) == Act::Nap;
            self.fox_decides(slot, target);
            let mob = self.entities.mob_mut(slot);
            if napped && act(mob) != Act::Nap {
                mob.state[fox::DROWSE] = self.rng.below(DROWSE) as u8;
            }
        }
        let target = self.fox_moves(slot, target);
        fox::tidy(self.entities.mob_mut(slot));
        target
    }

    fn fox_prey(&self, slot: Slot) -> Option<Living> {
        let prey = mind(self.entities.mob(slot))?.prey;
        (prey != 0).then(|| self.living_by_id(prey)).flatten()
    }

    fn fox_forgets(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        if let Some(mind) = mob.data_mut::<Mind>() {
            (mind.prey, mind.unseen) = (0, 0);
        }
        show(
            mob,
            fox::CROUCHING | fox::INTERESTED | fox::DEFENDING,
            false,
        );
    }

    /// Keeps its mind on its prey for as long as there is any to be had.
    fn fox_keeps_after(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let range = mob.follow_range();
        let kept = self.fox_prey(slot).filter(|&prey| {
            let alive = match prey {
                Living::Player(index) => attackable(&self.players[index]),
                Living::Mob(prey) => self.entities.mob(prey).health > 0.,
                Living::Stand(_) => false,
            };
            alive && distance_squared(mob.pos, prey.position(self)) <= range * range
        });
        let Some(prey) = kept else {
            if mind(mob).is_some_and(|mind| mind.prey != 0)
                || has(mob, fox::CROUCHING | fox::INTERESTED | fox::DEFENDING)
            {
                self.fox_forgets(slot);
            }
            return;
        };
        let (update, defends) = (mob.goal_update(), has(mob, fox::DEFENDING));
        if update {
            let seen = sees(mob, self.melee_target(prey).1, &self.world);
            let mind = mind_mut(self.entities.mob_mut(slot));
            mind.unseen = if seen { 0 } else { mind.unseen + 1 };
            if mind.unseen > LOST {
                self.fox_forgets(slot);
                return;
            }
        }
        if defends && self.rng.next_f32() < 0.05 {
            self.fox_noise(slot, "minecraft:entity.fox.aggro");
        }
    }

    /// Turns to whatever matters most, or carries on.
    fn fox_decides(&mut self, slot: Slot, target: Option<Target>) {
        self.fox_picks_prey(slot);
        let mob = self.entities.mob_mut(slot);
        match act(mob) {
            Act::Stuck if count_down(mob) > 0 => return,
            Act::Pounce if self.fox_pounces(slot) => return,
            Act::Stuck | Act::Pounce => {
                let mob = self.entities.mob_mut(slot);
                if act(mob) == Act::Pounce && has(mob, fox::FACE_DOWN) {
                    turns_to(mob, Act::Stuck, STUCK);
                    show(mob, fox::FACE_DOWN, true);
                    return;
                }
                turns_to(mob, Act::Idle, 0);
            }
            _ => {}
        }
        let mob = self.entities.mob_mut(slot);
        let courts = matches!(target.and_then(|t| t.pursuit), Some(Pursuit::Breed));
        if mob.panicking() || courts {
            // Whatever it was at when it was saved ends here too.
            show(mob, fox::SITTING | fox::SLEEPING, false);
            turns_to(mob, Act::Idle, 0);
            return;
        }
        if act(mob) != Act::Nap {
            show(mob, fox::SLEEPING, false);
        }
        let follows = matches!(target.and_then(|t| t.pursuit), Some(Pursuit::Parent));
        if self.fox_flees(slot)
            || self.fox_stalks(slot)
            || self.fox_shelters(slot)
            || self.fox_chases(slot)
            || self.fox_hops(slot)
            || self.fox_naps(slot)
        {
            return;
        }
        if follows {
            turns_to(self.entities.mob_mut(slot), Act::Idle, 0);
            return;
        }
        if !self.fox_forages(slot)
            && !self.fox_fetches(slot)
            && !self.fox_strolls(slot)
            && !self.fox_glances(slot)
        {
            self.fox_sits(slot);
        }
    }

    /// Where it goes and what it looks at, going by what it is up to.
    fn fox_moves(&mut self, slot: Slot, target: Option<Target>) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let prey = self.fox_prey(slot).map(|prey| self.melee_target(prey));
        let watched = prey.map(|(target, ..)| target);
        let onlooker = (fox::glance(mob) > 0).then(|| self.fox_onlooker(slot));
        let onlooker = onlooker.flatten();
        let chase = |speed| {
            watched.map(|prey| Target {
                pursuit: Some(Pursuit::Chase { speed }),
                ..prey
            })
        };
        match act(mob) {
            Act::Idle if mob.panicking() => None,
            Act::Idle | Act::Stroll if has(mob, fox::SITTING) => Some(watch(mob, onlooker)),
            Act::Idle if target.is_some_and(|target| target.pursuit.is_some()) => target,
            Act::Idle => Some(watch(mob, onlooker)),
            Act::Stroll => Some(walk(mob, 1.)),
            Act::Flee => {
                let near = self
                    .fox_threat(slot)
                    .is_some_and(|from| distance_squared(mob.pos, from) < 49.);
                Some(walk(mob, FLEE_PACES[usize::from(near)]))
            }
            Act::Stalk => chase(STALK_PACE),
            Act::Poise => Some(watch(mob, watched)),
            Act::Pounce => {
                self.fox_noses_down(slot);
                Some(watch(self.entities.mob(slot), watched))
            }
            Act::Hop => Some(watch(mob, watched)),
            Act::Stuck | Act::Nap => Some(watch(mob, None)),
            Act::Shelter => Some(walk(mob, 1.25)),
            Act::Chase => {
                self.fox_bites(slot);
                chase(CHASE_PACE)
            }
            Act::Forage => Some(self.fox_picks_berries(slot)),
            Act::Fetch => Some(walk(mob, ERRAND_PACE)),
            Act::Sit => {
                let angle = f64::from(fox::look(mob)) * std::f64::consts::TAU / 256.;
                let [x, y, z] = mob.pos;
                Some(Target {
                    feet: [x + angle.cos(), y, z + angle.sin()],
                    eyes: Some(y + mob.dimensions()[2]),
                    pursuit: Some(Pursuit::Hold),
                })
            }
        }
    }

    /// Goes for whoever hurt a friend, or for something to eat.
    fn fox_picks_prey(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        if has(mob, fox::DEFENDING) || matches!(act(mob), Act::Pounce | Act::Stuck) {
            return;
        }
        let foe = mind(mob).and_then(|mind| {
            let friends = mind.trusted.iter().flatten();
            friends.into_iter().find_map(|&friend| {
                let friend = self.players.iter().find(|p| p.uuid.as_u128() == friend)?;
                let hurt = friend.combat.credit > 0 && !friend.vitals.is_dead();
                let foe = friend.combat.last_attacker;
                (hurt && foe != 0 && foe != mob.id && foe != friend.entity_id).then_some(foe)
            })
        });
        if let Some(foe) = foe.filter(|_| self.rng.below(5) == 0) {
            let near = |foe: Living| {
                distance_squared(mob.pos, foe.position(self)) <= mob.follow_range().powi(2)
                    && sees(mob, self.melee_target(foe).1, &self.world)
            };
            let fair = match self.living_by_id(foe).filter(|&foe| near(foe)) {
                Some(Living::Player(index)) => {
                    let player = &self.players[index];
                    attackable(player) && !fox::trusts(mob, player.uuid.as_u128())
                }
                Some(Living::Mob(foe)) => {
                    let foe = self.entities.mob(foe);
                    foe.health > 0. && foe.type_id != mob.type_id
                }
                _ => false,
            };
            if fair {
                let mob = self.entities.mob_mut(slot);
                let mind = mind_mut(mob);
                (mind.prey, mind.unseen) = (foe, 0);
                show(mob, fox::DEFENDING, true);
                self.fox_noise(slot, "minecraft:entity.fox.aggro");
                return;
            }
        }
        if has(mob, fox::SLEEPING) || mind(mob).is_some_and(|mind| mind.prey != 0) {
            return;
        }
        // Red ones would rather have meat and white ones fish.
        let game: &dyn Fn(&Mob) -> bool = &|mob| {
            STALKED.contains(&mob.type_id.name()) || vanilla::turtle::is_easy_prey(mob, &self.world)
        };
        let fish: &dyn Fn(&Mob) -> bool = &|mob| FISHED.contains(&mob.type_id.name());
        let wanted = match fox::snowy(mob) {
            true => [(fish, 10), (game, 5)],
            false => [(game, 5), (fish, 10)],
        };
        for (wanted, odds) in wanted {
            if self.rng.below(odds) != 0 {
                continue;
            }
            let mob = self.entities.mob(slot);
            let found = self.nearby_companion(mob.pos, mob.follow_range(), |prey| {
                wanted(prey) && sees(mob, hostile::mob_eyes(prey), &self.world)
            });
            if let Some(prey) = found.map(|prey| self.entities.mob(prey).id) {
                let mind = mind_mut(self.entities.mob_mut(slot));
                (mind.prey, mind.unseen) = (prey, 0);
                return;
            }
        }
    }

    /// Whoever it is afraid of that is too near for it.
    fn fox_threat(&self, slot: Slot) -> Option<[f64; 3]> {
        let mob = self.entities.mob(slot);
        let beast = self.nearby_companion(mob.pos, WARY, |other| {
            FEARED.contains(&other.type_id.name())
                && owner(other).is_none()
                && sees(mob, hostile::mob_eyes(other), &self.world)
        });
        let beast = beast.map(|beast| self.entities.mob(beast).pos);
        let players = self.players.iter().filter(|p| {
            attackable(p)
                && !p.crouching()
                && !fox::trusts(mob, p.uuid.as_u128())
                && distance_squared(mob.pos, p.position) <= SHY * SHY
        });
        beast
            .into_iter()
            .chain(players.map(|p| p.position))
            .min_by(|&a, &b| distance_squared(mob.pos, a).total_cmp(&distance_squared(mob.pos, b)))
    }

    fn fox_flees(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob(slot);
        // One told to sit stays where it is, unlike one that sat down itself.
        let told = has(mob, fox::SITTING) && act(mob) != Act::Sit;
        if told || has(mob, fox::DEFENDING) {
            return false;
        }
        if act(mob) == Act::Flee {
            if mob.has_path() {
                return true;
            }
            turns_to(self.entities.mob_mut(slot), Act::Idle, 0);
        }
        let Some(from) = self.fox_threat(slot) else {
            return false;
        };
        let Some(to) = self.escape_from(slot, from, [16, 7]) else {
            return false;
        };
        let before = act(self.entities.mob(slot));
        if !self.sets_off(slot, to, Errand::Amble) {
            return false;
        }
        let mob = self.entities.mob_mut(slot);
        if before != Act::Flee {
            show(mob, !fox::DEFENDING, false);
            mob.set_aggressive(false);
        }
        begin(mob, Act::Flee, 0);
        true
    }

    fn fox_stalks(&mut self, slot: Slot) -> bool {
        let prey = self.fox_prey(slot).filter(|prey| match prey {
            Living::Mob(prey) => STALKED.contains(&self.entities.mob(*prey).type_id.name()),
            _ => false,
        });
        let mob = self.entities.mob_mut(slot);
        let stalking = matches!(act(mob), Act::Stalk | Act::Poise);
        let Some(prey) = prey.filter(|_| !has(mob, fox::DEFENDING)) else {
            if stalking {
                turns_to(mob, Act::Idle, 0);
            }
            return false;
        };
        if act(mob) == Act::Poise {
            if count_down(mob) == 0 && !self.fox_springs(slot, prey) {
                turns_to(self.entities.mob_mut(slot), Act::Idle, 0);
                return false;
            }
            return true;
        }
        let from = mob.pos;
        let near = distance_squared(from, prey.position(self)) <= POUNCE * POUNCE;
        let clear = stalking && near && self.fox_aims(slot, prey);
        let mob = self.entities.mob_mut(slot);
        match (stalking, near) {
            (_, false) => turns_to(mob, Act::Stalk, 0),
            // It keeps coming until it is ready to run it down.
            (true, true) if !clear => return false,
            (true, true) => {
                turns_to(mob, Act::Poise, CROUCH);
                show(mob, fox::CROUCHING | fox::INTERESTED, true);
            }
            (false, true) => return false,
        }
        true
    }

    /// Whether nothing is in the way of a leap at its prey.
    fn fox_aims(&self, slot: Slot, prey: Living) -> bool {
        let (from, to) = (self.entities.mob(slot).pos, prey.position(self));
        (0..6).all(|step| {
            let along = f64::from(step) / 6.;
            let [x, z] = [0, 2].map(|i| from[i] + (to[i] - from[i]) * along);
            (1..4).all(|up| {
                let at = block_at([x, from[1] + f64::from(up), z]);
                self.world.block(at).data().is_replaceable()
            })
        })
    }

    fn fox_springs(&mut self, slot: Slot, prey: Living) -> bool {
        let clear = self.fox_aims(slot, prey);
        let mob = self.entities.mob(slot);
        let (from, to) = (mob.pos, prey.position(self));
        let line: [f64; 3] = std::array::from_fn(|i| to[i] - from[i]);
        let length = line.iter().map(|v| v * v).sum::<f64>().sqrt();
        if !clear || length < 1e-4 || mob.vehicle != 0 {
            return false;
        }
        let mob = self.entities.mob_mut(slot);
        turns_to(mob, Act::Pounce, 0);
        show(mob, fox::CROUCHING | fox::POUNCING, true);
        mob.vel[0] += line[0] / length * 0.8;
        mob.vel[1] += 0.9;
        mob.vel[2] += line[2] / length * 0.8;
        mob.sync.mark_urgent();
        true
    }

    /// Bites whatever is under it on the way down. Says whether it is still
    /// in the middle of its pounce.
    fn fox_pounces(&mut self, slot: Slot) -> bool {
        let prey = self.fox_prey(slot);
        let mob = self.entities.mob_mut(slot);
        let [vx, vy, vz] = mob.vel;
        let slow = vy * vy < 0.05;
        let level = mind(mob).map_or(0., |mind| mind.pitch).abs() < 15.;
        let over = slow && mob.on_ground && level;
        let Some(prey) = prey.filter(|_| !over) else {
            return false;
        };
        let pitch = &mut mind_mut(mob).pitch;
        if vy * vy < 0.03 {
            *pitch *= 0.8;
        } else {
            *pitch = -vy.atan2(vx.hypot(vz)).to_degrees() as f32;
        }
        let (pos, grounded) = (mob.pos, mob.on_ground);
        if distance_squared(pos, prey.position(self)) <= 4. {
            self.strike_living(slot, prey, 2.);
        } else if grounded && self.world.block(block_at(pos)).block() == blocks::SNOW.block() {
            let mob = self.entities.mob_mut(slot);
            if let Some(mind) = mob.data_mut::<Mind>() {
                (mind.prey, mind.unseen) = (0, 0);
            }
            show(mob, fox::FACE_DOWN, true);
        }
        true
    }

    /// Turns its nose to its prey in the air.
    fn fox_noses_down(&mut self, slot: Slot) {
        let Some(prey) = self.fox_prey(slot) else {
            return;
        };
        let (_, eyes, _) = self.melee_target(prey);
        let mob = self.entities.mob_mut(slot);
        let from = hostile::mob_eyes(mob);
        let [dx, dy, dz] = std::array::from_fn(|i| eyes[i] - from[i]);
        let wanted = -dy.atan2(dx.hypot(dz)).to_degrees() as f32;
        let pitch = &mut mind_mut(mob).pitch;
        *pitch += (wanted - *pitch).clamp(-30., 30.);
    }

    fn fox_shelters(&mut self, slot: Slot) -> bool {
        let storm = self.world.storm_active();
        let day = self.world.sky_darken() < 4;
        let prey = self.fox_prey(slot).is_some();
        let mob = self.entities.mob_mut(slot);
        if act(mob) == Act::Shelter {
            if mob.has_path() {
                return true;
            }
            turns_to(mob, Act::Idle, 0);
        }
        let due = waited(mob, fox::SHELTER) && day;
        if due {
            mob.state[fox::SHELTER] = SHELTER;
        }
        let from = block_at(mob.pos);
        if !(due || storm) || prey || matches!(act(mob), Act::Nap) || !self.world.sees_sky(from) {
            return false;
        }
        let spot = (0..10).find_map(|_| {
            let [x, y, z] = [10, 3, 10].map(|n| self.rng.between(-n, n) as i32);
            let at = BlockPos::new(from.x + x, from.y + y, from.z + z);
            (!self.world.sees_sky(at) && !self.fox_likes(at)).then_some(at)
        });
        let Some(spot) = spot else {
            return false;
        };
        turns_to(self.entities.mob_mut(slot), Act::Shelter, 0);
        // It does nothing else for now even if it is there already.
        self.sets_off(slot, spot, Errand::Beside);
        true
    }

    /// Grass, or somewhere light.
    fn fox_likes(&self, at: BlockPos) -> bool {
        let ground = self.world.block(BlockPos::new(at.x, at.y - 1, at.z));
        ground.block() == blocks::GRASS_BLOCK.block() || self.world.brightness(at) >= 12
    }

    /// Runs its prey down. It only looks for a way there now and then.
    fn fox_chases(&mut self, slot: Slot) -> bool {
        let prey = self.fox_prey(slot);
        let mob = self.entities.mob_mut(slot);
        if act(mob) == Act::Chase {
            if prey.is_some() {
                return true;
            }
            turns_to(mob, Act::Idle, 0);
        }
        let settled = fox::SITTING | fox::SLEEPING | fox::CROUCHING | fox::FACE_DOWN;
        if has(mob, settled) || fox::patience(mob) > 0 {
            return false;
        }
        fox::set_patience(mob, BITE);
        if prey.is_none() {
            return false;
        }
        turns_to(mob, Act::Chase, 0);
        true
    }

    /// Hops at prey that is close by, until it lands.
    fn fox_hops(&mut self, slot: Slot) -> bool {
        let prey = self.fox_prey(slot).map(|prey| prey.position(self));
        let mob = self.entities.mob_mut(slot);
        if act(mob) == Act::Hop {
            if !mob.on_ground {
                return true;
            }
            turns_to(mob, Act::Idle, 0);
        }
        let settled = fox::SITTING | fox::SLEEPING | fox::CROUCHING | fox::FACE_DOWN;
        let Some(prey) = prey.filter(|_| !has(mob, settled)) else {
            return false;
        };
        if !spider::hop(mob, prey, 0.4_f32.into(), &mut self.rng) {
            return false;
        }
        turns_to(mob, Act::Hop, 0);
        true
    }

    fn fox_bites(&mut self, slot: Slot) {
        let Some(prey) = self.fox_prey(slot) else {
            return;
        };
        let (_, eyes, bounds) = self.melee_target(prey);
        let mob = self.entities.mob_mut(slot);
        let mind = mind_mut(mob);
        mind.cooldown = mind.cooldown.saturating_sub(1);
        if mind.cooldown > 0
            || !melee_reach(mob.bbox(), bounds, REACH)
            || !sees(mob, eyes, &self.world)
        {
            return;
        }
        mind_mut(mob).cooldown = BITE;
        self.strike_living(slot, prey, 2.);
        self.fox_noise(slot, "minecraft:entity.fox.bite");
    }

    /// Whether there is anybody about to keep it on its guard.
    fn fox_uneasy(&self, slot: Slot) -> bool {
        let mob = self.entities.mob(slot);
        let mut area = mob.bbox();
        for (axis, reach) in [12., 6., 12.].into_iter().enumerate() {
            area.min[axis] -= reach;
            area.max[axis] += reach;
        }
        let near = |pos, bounds: &Aabb| {
            distance_squared(mob.pos, pos) <= 144. && crate::entity::intersects(&area, bounds)
        };
        let player = self.players.iter().any(|p| {
            attackable(p)
                && !p.crouching()
                && p.sleep.bed.is_none()
                && !fox::trusts(mob, p.uuid.as_u128())
                && near(p.position, &p.hitbox())
        });
        let mut uneasy = player;
        self.entities.visit_sections(&area, |other| {
            if uneasy || other == slot {
                return;
            }
            uneasy = if other.is_mob() {
                let other = self.entities.mob(other);
                let asleep = other
                    .ty
                    .hooks
                    .is_sleeping
                    .is_some_and(|asleep| asleep(other));
                other.type_id != mob.type_id
                    && other.health > 0.
                    && !asleep
                    && (other.ty.hooks.companion().is_none() || owner(other).is_none())
                    && near(other.pos, &other.bbox())
            } else {
                other.pool() == crate::entity::STANDS && {
                    let stand = self.entities.stand(other);
                    near(stand.pos, &stand.bounds())
                }
            };
        });
        uneasy
    }

    fn fox_naps(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob_mut(slot);
        let napping = act(mob) == Act::Nap;
        if !napping && !waited(mob, fox::DROWSE) {
            return false;
        }
        let mob = self.entities.mob(slot);
        let at = block_at(mob.pos);
        let quiet = self.world.sky_darken() < 4
            && !self.world.storm_active()
            && !self.world.sees_sky(at)
            && self.fox_likes(at)
            && mob.travel_fluid(&self.world).is_none()
            && !self.fox_uneasy(slot);
        let mob = self.entities.mob_mut(slot);
        if quiet && !napping {
            turns_to(mob, Act::Nap, 0);
            show(mob, fox::SLEEPING, true);
        } else if !quiet && napping {
            turns_to(mob, Act::Idle, 0);
        }
        quiet
    }

    /// The nearest plant with berries on it.
    fn fox_finds_berries(&self, from: BlockPos) -> Option<BlockPos> {
        let mut best = None;
        for x in (from.x - PLANTS) >> 4..=(from.x + PLANTS) >> 4 {
            for z in (from.z - PLANTS) >> 4..=(from.z + PLANTS) >> 4 {
                let Some(chunk) = self.world.loaded(ChunkPos { x, z }) else {
                    continue;
                };
                chunk.find_blocks(from.y - 1..=from.y, ripe, |dx, y, dz| {
                    let at = BlockPos::new(x * 16 + dx as i32, y, z * 16 + dz as i32);
                    let ring = (at.x - from.x).abs().max((at.z - from.z).abs());
                    let key = (from.y - at.y, ring, at.x, at.z);
                    if ring < PLANTS && best.is_none_or(|(old, _)| key < old) {
                        best = Some((key, at));
                    }
                });
            }
        }
        best.map(|(_, at)| at)
    }

    fn fox_forages(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob_mut(slot);
        if act(mob) == Act::Forage {
            let plant = mind(mob).and_then(|mind| mind.plant);
            let there = plant.is_some_and(|at| ripe(self.world.block(at)));
            if there && mind(mob).is_some_and(|mind| mind.tries <= 1200) {
                return true;
            }
            turns_to(mob, Act::Idle, 0);
        }
        if !waited(mob, fox::FORAGE) {
            return false;
        }
        mob.state[fox::FORAGE] = 100 + self.rng.below(100) as u8;
        let Some(plant) = self.fox_finds_berries(block_at(self.entities.mob(slot).pos)) else {
            return false;
        };
        let mob = self.entities.mob_mut(slot);
        turns_to(mob, Act::Forage, 0);
        mind_mut(mob).plant = Some(plant);
        true
    }

    /// Makes for the plant it is after and helps itself.
    fn fox_picks_berries(&mut self, slot: Slot) -> Target {
        let mob = self.entities.mob_mut(slot);
        let pos = mob.pos;
        let mind = mind_mut(mob);
        let plant = mind.plant.expect("a plant to forage from");
        let above = BlockPos::new(plant.x, plant.y + 1, plant.z);
        let centre = [above.x, above.y, above.z].map(|n| f64::from(n) + 0.5);
        if distance_squared(pos, centre) <= 4. {
            mind.waited = mind.waited.saturating_add(1);
            let ready = mind.waited >= PICKING;
            let rules = self.world.game_rules();
            if ready && rules.get_bool("minecraft:mob_griefing", true) {
                self.fox_picks(slot, plant);
            }
        } else {
            let replan = mind.tries.is_multiple_of(100);
            mind.tries += 1;
            if replan {
                self.sets_off(slot, above, Errand::Amble);
            }
            if self.rng.next_f32() < 0.05 {
                self.fox_noise(slot, "minecraft:entity.fox.sniff");
            }
        }
        walk(self.entities.mob(slot), ERRAND_PACE)
    }

    fn fox_picks(&mut self, slot: Slot, plant: BlockPos) {
        let bush = self.world.block(plant).block() == blocks::SWEET_BERRY_BUSH.block();
        let mut level = blocks!(self);
        let picked = crate::block::pick_berries(&mut level, plant);
        let effects = level.effects;
        self.apply_effects(effects);
        let mob = self.entities.mob(slot);
        let mut spare = mob.equipment("mainhand").is_empty() && bush;
        for stack in picked {
            let mouth = u8::from(std::mem::take(&mut spare));
            if mouth > 0 {
                self.mob_hand(slot, Hand::Main, stack.with_count(1));
                self.fox_starts_chewing(slot);
            }
            self.spawn_block_drop(plant, stack.with_count(stack.count() - i32::from(mouth)));
        }
        if bush {
            self.fox_noise(slot, "minecraft:block.sweet_berry_bush.pick_berries");
        }
    }

    /// The nearest thing on the ground it could pick up.
    fn fox_scents(&self, slot: Slot) -> Option<[f64; 3]> {
        if !self.entities.has_items() {
            return None;
        }
        let mob = self.entities.mob(slot);
        let rules = self.world.game_rules();
        if !mob.picks_up_loot()
            || !mob.equipment("mainhand").is_empty()
            || !rules.get_bool("minecraft:mob_griefing", true)
        {
            return None;
        }
        let mut area = mob.bbox();
        for axis in 0..3 {
            area.min[axis] -= NOSE_FOR_FOOD;
            area.max[axis] += NOSE_FOR_FOOD;
        }
        let mut best = None;
        self.entities.visit_items_in(&area, |item| {
            let item = self.entities.item(item);
            let away = distance_squared(mob.pos, item.pos);
            if !item.removed
                && item.pickup_delay == 0
                && best.is_none_or(|(nearest, _)| away < nearest)
            {
                best = Some((away, item.pos));
            }
        });
        best.map(|(_, at)| at)
    }

    /// Goes after something on the ground. It finishes its walk even if that
    /// takes it out of range.
    fn fox_fetches(&mut self, slot: Slot) -> bool {
        let fetching = act(self.entities.mob(slot)) == Act::Fetch;
        let seated = has(self.entities.mob(slot), fox::SITTING);
        let free = !seated && self.fox_prey(slot).is_none();
        if !fetching && (!free || self.rng.below(5) != 0) {
            return false;
        }
        let found = self.fox_scents(slot).filter(|_| free).map(block_at);
        let mob = self.entities.mob_mut(slot);
        if !free || found.is_none() && !(fetching && mob.has_path()) {
            if fetching {
                turns_to(mob, Act::Idle, 0);
            }
            return false;
        }
        turns_to(mob, Act::Fetch, 0);
        if let Some(to) = found.filter(|&to| mob.path_target() != Some(to)) {
            self.sets_off(slot, to, Errand::Amble);
        }
        true
    }

    /// Goes for a walk now and then, even if it has only just sat down.
    fn fox_strolls(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob_mut(slot);
        let told = has(mob, fox::SITTING) && act(mob) != Act::Sit;
        if act(mob) == Act::Stroll {
            if told || mob.has_path() {
                return true;
            }
            turns_to(mob, Act::Idle, 0);
        }
        if !fox::strolls(mob) || self.rng.below(60) != 0 {
            return false;
        }
        let Some(to) = self.stroll_place(slot, [10, 7]) else {
            return false;
        };
        let mob = self.entities.mob_mut(slot);
        if told {
            begin(mob, Act::Stroll, 0);
            return true;
        }
        turns_to(mob, Act::Stroll, 0);
        self.sets_off(slot, to, Errand::Amble)
    }

    /// The nearest player it might look at.
    fn fox_onlooker(&self, slot: Slot) -> Option<Target> {
        let from = self.entities.mob(slot).pos;
        let away = |p: &&Player| distance_squared(from, p.position);
        let near = |p: &&Player| {
            !p.vitals.is_dead() && p.game_mode != GameMode::Spectator && away(p) <= GAZE * GAZE
        };
        let players = self.players.iter().filter(near);
        let player = players.min_by(|a, b| away(a).total_cmp(&away(b)))?;
        Some(Target {
            feet: player.position,
            eyes: Some(player.actor().eye_position()[1]),
            pursuit: None,
        })
    }

    /// Looks at a player for a while, which gets it up from a sit.
    fn fox_glances(&mut self, slot: Slot) -> bool {
        let left = fox::glance(self.entities.mob(slot));
        if left == 0 && self.rng.below(50) != 0 {
            return false;
        }
        let near = self.fox_onlooker(slot).is_some();
        let mob = self.entities.mob_mut(slot);
        let left = match (near, left) {
            (false, _) => 0,
            (true, 0) => 20 + self.rng.below(20) as u8,
            (true, left) => left - 1,
        };
        fox::set_glance(mob, left);
        if left > 0 && act(mob) == Act::Sit {
            turns_to(mob, Act::Idle, 0);
        }
        left > 0
    }

    /// Sits down now and then and has a look around.
    fn fox_sits(&mut self, slot: Slot) {
        let hunting = self.fox_prey(slot).is_some();
        let mob = self.entities.mob_mut(slot);
        if act(mob) == Act::Sit {
            if count_down(mob) > 0 {
                return;
            }
            let looks = fox::looks(mob) - 1;
            fox::set_looks(mob, looks);
            if looks == 0 {
                turns_to(mob, Act::Idle, 0);
                return;
            }
        } else {
            let still = act(mob) == Act::Idle && !mob.has_path() && !hunting;
            if !still || self.rng.next_f32() >= 0.02 || self.fox_uneasy(slot) {
                return;
            }
            let mob = self.entities.mob_mut(slot);
            turns_to(mob, Act::Sit, 0);
            fox::set_looks(mob, 2 + self.rng.below(3) as u8);
            show(mob, fox::SITTING, true);
        }
        let mob = self.entities.mob_mut(slot);
        begin(mob, Act::Sit, 40 + self.rng.below(10) as u8);
        fox::set_look(mob, self.rng.below(256) as u8);
    }

    fn fox_starts_chewing(&mut self, slot: Slot) {
        if let Some(mind) = self.entities.mob_mut(slot).data_mut::<Mind>() {
            mind.chewed = 0;
        }
    }

    /// Gets through what it carries, if that is food and it has the time.
    fn fox_chews(&mut self, slot: Slot) {
        let mob = self.entities.mob(slot);
        let held = mob.equipment("mainhand");
        if held.is_empty() || !edible(&held) {
            if mind(mob).is_some_and(|mind| mind.chewed != 0) {
                self.fox_starts_chewing(slot);
            }
            return;
        }
        let idle = self.fox_prey(slot).is_none();
        let mob = self.entities.mob_mut(slot);
        let free = idle && mob.on_ground && !has(mob, fox::SLEEPING);
        let mind = mind_mut(mob);
        mind.chewed = mind.chewed.saturating_add(1);
        let chewed = mind.chewed;
        if !free {
            return;
        }
        if chewed > MEAL {
            let rest = self.mob_eats(slot, &held);
            self.mob_hand(slot, Hand::Main, rest);
            self.fox_starts_chewing(slot);
        } else if chewed > TASTING && self.rng.next_f32() < 0.1 {
            self.fox_noise(slot, "minecraft:entity.fox.eat");
            let entity_id = self.entities.mob(slot).id;
            let event = CHEWS;
            self.broadcast_entity(entity_id, encode(&play::EntityEvent { entity_id, event }));
        }
    }

    /// One off the ground goes in its mouth. It spits out what it can't eat
    /// for something it can.
    pub(crate) fn fox_takes(&mut self, slot: Slot, item: Slot) {
        let held = self.entities.mob(slot).equipment("mainhand");
        let stack = self.entities.item(item).stack.with_count(1);
        if !held.is_empty() && (edible(&held) || !edible(&stack)) {
            return;
        }
        self.fox_spits(slot, held);
        let mob = self.entities.mob_mut(slot);
        mob.set_equipment("mainhand", &stack, Some(2.));
        self.take_from_ground(slot, item, &stack);
        self.mob_hand(slot, Hand::Main, stack);
        self.fox_starts_chewing(slot);
    }

    /// Throws what it had in its mouth ahead of it.
    fn fox_spits(&mut self, slot: Slot, held: ItemStack) {
        if held.is_empty() {
            return;
        }
        self.fox_noise(slot, "minecraft:entity.fox.spit");
        let mob = self.entities.mob(slot);
        let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
        let [x, y, z] = mob.pos;
        let at = [x - sin, y + 1., z + cos];
        let uuid = mob.uuid.as_u128();
        self.spawn_item(at, [0.; 3], held, 40, Some(uuid));
    }

    /// A lonely fox screeches at night in place of its usual call.
    pub(crate) fn fox_screeches(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob(slot);
        let pos = mob.pos;
        let alone = |game: &Self| {
            !game.players.iter().any(|p| {
                p.game_mode != GameMode::Spectator && distance_squared(pos, p.position) < SHY * SHY
            })
        };
        if has(mob, fox::SLEEPING) || self.world.sky_darken() < 4 || !alone(self) {
            return false;
        }
        for volume in [2., 1.] {
            if self.rng.next_f32() < 0.1 {
                if !self.entities.mob(slot).flags.silent() {
                    let pitch = (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + 1.;
                    self.entity_sound("minecraft:entity.fox.screech", pos, volume, pitch);
                }
                return true;
            }
        }
        false
    }

    /// Its nose points where it is going in the middle of a pounce.
    pub(crate) fn fox_moved(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        if act(mob) == Act::Pounce
            && let Some(pitch) = mind(mob).map(|mind| mind.pitch)
        {
            mob.pitch = pitch;
        }
    }

    fn fox_noise(&mut self, slot: Slot, sound: &str) {
        let mob = self.entities.mob(slot);
        if !mob.flags.silent() {
            self.entity_sound(sound, mob.pos, 1., 1.);
        }
    }
}
