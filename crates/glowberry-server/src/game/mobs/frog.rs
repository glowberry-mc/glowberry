//! A frog croaks, wanders, hunts small slimes and leaps out of places it
//! can't walk from. Every choice is made on its own tick.
use super::*;
use crate::{
    block::{BlockWorld, flags},
    entity::mob::{block_at, heading, navigation::Step},
    game::effects::Living,
    world::World,
};
use glowberry_data::{Aabb, ItemId, block};
use std::sync::Arc;
use vanilla::{
    cube,
    frog::{self, Act, act, begin},
};

const CROAK: u8 = 60;
const CROUCH: u8 = 40;
const LICK: u8 = 7;
const HUNT_RANGE: f64 = 10.;
const TONGUE_REACH: f64 = 1.75;
const LEAP_REACH: i32 = 4;
const LEAP_HEIGHT: i32 = 2;
const GRAVITY: f64 = 0.08;

fn go(at: [f64; 3], speed: f32) -> Target {
    Target {
        feet: at,
        eyes: None,
        pursuit: Some(Pursuit::Visit { speed, close: 0. }),
    }
}

fn hold(mob: &Mob) -> Target {
    Target {
        feet: mob.pos,
        eyes: None,
        pursuit: Some(Pursuit::Hold),
    }
}

/// Somewhere to land: an open cell over a floor no higher than its base.
fn landing(world: &World, at: BlockPos) -> bool {
    let cell = world.block(at).data();
    if !cell.collision.boxes().is_empty() || !cell.fluid.is_empty() {
        return false;
    }
    let below = world.block(BlockPos::new(at.x, at.y - 1, at.z)).data();
    let top = |state: &glowberry_data::BlockStateData| {
        let tops = state.collision.boxes().iter().map(|b| b.max[1]);
        tops.fold(0., f64::max)
    };
    (0.001..=1.).contains(&top(below))
}

/// The launch that carries a frog into `target`, stopping half a block short
/// of its centre. There is no drag on the way.
fn launch(from: [f64; 3], target: BlockPos, degrees: u8) -> Option<[f64; 3]> {
    let dx = f64::from(target.x) + 0.5 - from[0];
    let dy = f64::from(target.y) + 0.5 - from[1];
    let dz = f64::from(target.z) + 0.5 - from[2];
    let across = dx.hypot(dz);
    let short = across - 0.5;
    let (sin, cos) = f64::from(degrees).to_radians().sin_cos();
    let rise = short * sin / cos - dy;
    if across <= 0.5 || rise <= 0. {
        return None;
    }
    let speed = (GRAVITY * short * short / (2. * cos * cos * rise)).sqrt() * 0.95;
    let flat = speed * cos / across;
    Some([dx * flat, speed * sin, dz * flat])
}

/// Whether the arc keeps clear of blocks until it comes down on its target.
fn clear(world: &World, mob: &Mob, target: BlockPos, mut velocity: [f64; 3]) -> bool {
    let mut bounds = mob.bbox();
    for _ in 0..64 {
        let moved = physics::collide(world, &bounds, velocity);
        let walled = moved.collided[0] || moved.collided[2];
        let bumped = moved.collided[1] && velocity[1] > 0.;
        for axis in 0..3 {
            bounds.min[axis] += moved.delta[axis];
            bounds.max[axis] += moved.delta[axis];
        }
        let down = bounds.min[1] < f64::from(target.y);
        if walled || bumped || moved.collided[1] || down {
            let landed = down || moved.landed(velocity[1]);
            return landed && bounds.min[1] < f64::from(target.y) + 1.;
        }
        velocity[1] -= GRAVITY;
    }
    false
}

/// The dry cell and the water beside it where it can leave its eggs.
fn nursery(world: &World, from: BlockPos) -> Option<BlockPos> {
    let mut best = None;
    let mut nearest = i32::MAX;
    for dx in -8_i32..=8 {
        for dz in -8_i32..=8 {
            for dy in -2_i32..=2 {
                let distance = dx * dx + dy * dy + dz * dz;
                let at = BlockPos::new(from.x + dx, from.y + dy, from.z + dz);
                if distance < nearest && landing(world, at) && spawning_water(world, at).is_some() {
                    nearest = distance;
                    best = Some(at);
                }
            }
        }
    }
    best
}

/// The open cell above water next to a frog standing at `at`.
fn spawning_water(world: &World, at: BlockPos) -> Option<BlockPos> {
    [(0, -1), (1, 0), (0, 1), (-1, 0)]
        .into_iter()
        .map(|(x, z)| BlockPos::new(at.x + x, at.y, at.z + z))
        .find(|&cell| {
            let water = world
                .block(BlockPos::new(cell.x, cell.y - 1, cell.z))
                .data();
            world.block(cell).data().is_air()
                && water.fluid.is_water()
                && water.collision.boxes().is_empty()
        })
}

impl Game {
    pub(crate) fn frog_goal(&mut self, slot: Slot, target: Option<Target>) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. {
            return None;
        }
        if mob.ticks == 0 && frog::rest(mob) == 0 {
            frog::set_rest(mob, 100 + self.rng.below(41) as u8);
        }
        let wet = mob.travel_fluid(&self.world).is_some();
        frog::set_rest(mob, frog::rest(mob).saturating_sub(1));
        match act(mob) {
            Act::Leap if wet => begin(mob, Act::Landed, 0),
            Act::Leap => return Some(hold(mob)),
            Act::Lick => return self.lick(slot),
            _ => {}
        }
        if act(mob) == Act::Landed {
            frog::set_rest(mob, 100 + self.rng.below(41) as u8);
            begin(mob, Act::Idle, 0);
        }
        if mob.vehicle != 0 {
            return None;
        }
        if mob.panicking() {
            self.forget_prey(slot);
            let mob = self.entities.mob_mut(slot);
            if act(mob) != Act::Idle {
                begin(mob, Act::Idle, 0);
            }
            return None;
        }
        // It settles before it first looks around for food.
        if mob.goals.in_love() == 0
            && mob.ticks > 0
            && let Some(chase) = self.frog_hunt(slot)
        {
            return Some(chase);
        }
        let mob = self.entities.mob_mut(slot);
        if act(mob) == Act::Crouch {
            // The step hook launches it once the crouch is over.
            return Some(hold(mob));
        }
        if target.is_some_and(|t| t.pursuit.is_some()) {
            if act(mob) != Act::Idle {
                begin(mob, Act::Idle, 0);
            }
            return target;
        }
        if frog::rest(mob) == 0 && mob.on_ground && !wet {
            // A frog on its way somewhere lets the chance go.
            if act(mob) != Act::Stroll && self.plan_leap(slot) {
                let mob = self.entities.mob_mut(slot);
                begin(mob, Act::Crouch, CROUCH);
                return Some(hold(mob));
            }
            let delay = 50 + self.rng.below(21) as u8;
            frog::set_rest(self.entities.mob_mut(slot), delay);
        }
        if frog::carries_eggs(self.entities.mob(slot))
            && !wet
            && let Some(shore) = self.frog_shore(slot)
        {
            return Some(shore);
        }
        self.frog_idle(slot, target, wet)
    }

    fn frog_idle(&mut self, slot: Slot, target: Option<Target>, wet: bool) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        let look = |mob: &Mob| {
            let mut idle = target.unwrap_or(hold(mob));
            idle.pursuit = Some(Pursuit::Hold);
            Some(idle)
        };
        match act(mob) {
            Act::Croak if !wet => {
                if frog::count_down(mob) == 0 {
                    begin(mob, Act::Idle, 1);
                }
                look(mob)
            }
            Act::Stroll => {
                // One route is the whole stroll. A long one is given up.
                let searching = frog::timer(mob) <= frog::SEARCH;
                if searching && mob.has_path() {
                    begin(mob, Act::Stroll, 150 + self.rng.below(101) as u8);
                    return None;
                }
                let left = frog::count_down(mob);
                if left == 0 || (!searching && (left <= frog::SEARCH || !mob.has_path())) {
                    mob.reset_navigation();
                    begin(mob, Act::Idle, 1);
                }
                None
            }
            _ if wet => {
                begin(mob, Act::Stroll, frog::SEARCH);
                None
            }
            _ => {
                if frog::timer(mob) > 0 && self.rng.below(5) < 2 {
                    return look(mob);
                }
                if self.rng.below(5) == 0 {
                    mob.reset_navigation();
                    begin(mob, Act::Stroll, frog::SEARCH);
                    return None;
                }
                begin(mob, Act::Croak, CROAK);
                look(mob)
            }
        }
    }

    fn forget_prey(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        if mob.goal_target != 0 && mob.goals.in_love() == 0 {
            mob.goal_target = 0;
            mob.sync.dirty = true;
        }
    }

    fn frog_prey(&self, slot: Slot) -> Option<Slot> {
        let mob = self.entities.mob(slot);
        let edible = |other: &Mob| {
            tags::entity_type::FROG_FOOD.contains(other.type_id.0)
                && cube::size(other) == 1
                && other.health > 0.
        };
        if mob.goal_target != 0
            && let Some(prey) = self.entities.by_id(mob.goal_target).filter(|s| s.is_mob())
        {
            let other = self.entities.mob(prey);
            let near = distance_squared(mob.pos, other.pos) < HUNT_RANGE * HUNT_RANGE;
            if near && edible(other) {
                return Some(prey);
            }
        }
        // It only looks up between croaks and strolls.
        if act(mob) != Act::Idle {
            return None;
        }
        let area = Aabb {
            min: mob.pos.map(|v| v - HUNT_RANGE),
            max: mob.pos.map(|v| v + HUNT_RANGE),
        };
        let mut best = HUNT_RANGE * HUNT_RANGE;
        let mut prey = None;
        self.entities.visit_sections(&area, |other| {
            if !other.is_mob() {
                return;
            }
            let candidate = self.entities.mob(other);
            let distance = distance_squared(mob.pos, candidate.pos);
            if distance < best
                && edible(candidate)
                && hostile::sees(mob, hostile::mob_eyes(candidate), &self.world)
            {
                best = distance;
                prey = Some(other);
            }
        });
        prey
    }

    fn frog_hunt(&mut self, slot: Slot) -> Option<Target> {
        let Some(prey) = self.frog_prey(slot) else {
            self.forget_prey(slot);
            return None;
        };
        let (id, feet) = (self.entities.mob(prey).id, self.entities.mob(prey).pos);
        let mob = self.entities.mob_mut(slot);
        if mob.goal_target != id {
            mob.goal_target = id;
            mob.sync.dirty = true;
        }
        if distance_squared(mob.pos, feet) < TONGUE_REACH * TONGUE_REACH {
            begin(mob, Act::Lick, LICK);
            let (pos, silent) = (mob.pos, mob.flags.silent());
            mob.yaw = heading(feet[0] - pos[0], feet[2] - pos[2]);
            let held = hold(mob);
            if !silent {
                self.entity_sound("minecraft:entity.frog.tongue", pos, 2., 1.);
            }
            return Some(held);
        }
        Some(go(feet, 2.))
    }

    fn lick(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob_mut(slot);
        let held = Some(hold(mob));
        if frog::count_down(mob) > 0 {
            return held;
        }
        begin(mob, Act::Idle, 0);
        let (pos, silent, id) = (mob.pos, mob.flags.silent(), mob.goal_target);
        if let Some(prey) = self.entities.by_id(id).filter(|s| s.is_mob())
            && self.entities.mob(prey).health > 0.
        {
            if !silent {
                self.entity_sound("minecraft:entity.frog.eat", pos, 2., 1.);
            }
            self.strike_living(slot, Living::Mob(prey), 10.);
            let prey = self.entities.mob_mut(prey);
            if prey.health <= 0. {
                // Swallowed whole, with no body left behind.
                prey.death_ticks = 20;
            }
        }
        self.forget_prey(slot);
        held
    }

    /// Walks to the bank and leaves the eggs on the water beside it.
    fn frog_shore(&mut self, slot: Slot) -> Option<Target> {
        let mob = self.entities.mob(slot);
        let at = block_at(mob.pos);
        if mob.on_ground
            && let Some(cell) = spawning_water(&self.world, at)
        {
            let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
            level.set_block(cell, block::FROGSPAWN, flags::DEFAULT);
            level.play_sound(None, cell, "minecraft:entity.frog.lay_spawn", 1., 1.);
            let effects = level.effects;
            self.apply_effects(effects);
            frog::set_eggs(self.entities.mob_mut(slot), false);
            return None;
        }
        // It finishes its croak or stroll first.
        if act(mob) != Act::Idle {
            return None;
        }
        let shore = match mob.path_target() {
            Some(shore) => shore,
            // Routes are only planned on a goal update.
            None if mob.goal_update() => nursery(&self.world, at)?,
            None => return Some(hold(mob)),
        };
        let [x, y, z] = [shore.x, shore.y, shore.z].map(f64::from);
        Some(go([x + 0.5, y, z + 0.5], 1.))
    }

    /// Picks a landing it can't reach on foot, favouring far ones and, now
    /// and then, only lily pads and dripleaves.
    fn plan_leap(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob(slot);
        let from = block_at(mob.pos);
        let mut cells = SmallVec::<[BlockPos; 128]>::new();
        for dx in -LEAP_REACH..=LEAP_REACH {
            for dy in -LEAP_HEIGHT..=LEAP_HEIGHT {
                for dz in -LEAP_REACH..=LEAP_REACH {
                    let at = BlockPos::new(from.x + dx, from.y + dy, from.z + dz);
                    if (dx, dz) != (0, 0) && landing(&self.world, at) {
                        cells.push(at);
                    }
                }
            }
        }
        let preferred = |world: &World, at: BlockPos| {
            let below = world.block(BlockPos::new(at.x, at.y - 1, at.z)).block();
            tags::block::FROG_PREFER_JUMP_TO.contains(below.0)
        };
        if self.rng.below(10) < 3 && cells.iter().any(|&at| preferred(&self.world, at)) {
            cells.retain(|&mut at| preferred(&self.world, at));
        }
        let weight = |at: BlockPos| {
            let [x, y, z] = [at.x - from.x, at.y - from.y, at.z - from.z];
            (x * x + y * y + z * z) as u32
        };
        let total = cells.iter().map(|&at| weight(at)).sum::<u32>();
        if total == 0 {
            return false;
        }
        // Hemmed in by something right beside it, it often stays put. The share
        // fits the ring, the near puddle and the close pillar in the probe.
        let hemmed = cells
            .iter()
            .filter(|at| {
                let flat = (at.x - from.x).abs().max((at.z - from.z).abs());
                at.y == from.y && flat <= 2
            })
            .count()
            < 24;
        if hemmed && self.rng.below(5) < 2 {
            return false;
        }
        let reach = LEAP_REACH as u32;
        self.pathfinder.survey(&self.world, mob, reach, 70);
        for _ in 0..20 {
            let mut draw = self.rng.below(total);
            let Some(&target) = cells.iter().find(|&&at| {
                let share = weight(at);
                let hit = draw < share;
                draw = draw.wrapping_sub(share);
                hit
            }) else {
                break;
            };
            if self.pathfinder.strolls_to(from, target) {
                continue;
            }
            if let Some(degrees) = self.leap_angle(slot, target) {
                frog::set_leap(self.entities.mob_mut(slot), target, degrees);
                return true;
            }
        }
        false
    }

    fn leap_angle(&mut self, slot: Slot, target: BlockPos) -> Option<u8> {
        let mob = self.entities.mob(slot);
        let mut angles = [65, 70, 75, 80];
        for i in (1..angles.len()).rev() {
            angles.swap(i, self.rng.below(i as u32 + 1) as usize);
        }
        angles.into_iter().find(|&degrees| {
            launch(mob.pos, target, degrees)
                .is_some_and(|velocity| clear(&self.world, mob, target, velocity))
        })
    }

    pub(crate) fn frog_step(&mut self, slot: Slot, step: Option<Step>) -> Option<Step> {
        let mob = self.entities.mob_mut(slot);
        if mob.no_ai || mob.health <= 0. || mob.vehicle != 0 {
            return step;
        }
        if act(mob) != Act::Crouch {
            if let Some(step) = step
                && mob.travel_fluid(&self.world).is_none()
            {
                let [x, _, z] = mob.pos;
                mob.yaw = heading(step.point[0] - x, step.point[2] - z);
            }
            return step;
        }
        if frog::count_down(mob) > 0 {
            return None;
        }
        let (target, degrees) = frog::leap(mob);
        let Some(velocity) = launch(mob.pos, target, degrees).filter(|_| mob.on_ground) else {
            begin(mob, Act::Landed, 0);
            return None;
        };
        mob.vel = velocity;
        mob.yaw = heading(velocity[0], velocity[2]);
        mob.head_yaw = mob.yaw;
        mob.sync.mark_urgent();
        begin(mob, Act::Leap, 0);
        let (pos, silent) = (mob.pos, mob.flags.silent());
        if !silent {
            self.entity_sound("minecraft:entity.frog.long_jump", pos, 1., 1.);
        }
        None
    }

    /// Frogspawn scatters its tadpoles through the upper half of its block.
    /// Eggs say where their babies go.
    pub(in crate::game) fn hatch(
        &mut self,
        at: BlockPos,
        young: &str,
        count: u8,
        facing: Option<f32>,
    ) {
        let Some(ty) =
            EntityTypeId::from_name(young).and_then(|id| self.world.mob_registry().get(id))
        else {
            return;
        };
        let [x, y, z] = [at.x, at.y, at.z].map(f64::from);
        for nth in 0..count {
            if let Some(hatching) = ty.hatching() {
                let ([dx, dy, dz], yaw) = (hatching.place)(nth, &mut self.rng);
                let yaw = facing.unwrap_or(yaw);
                let slot = self.spawn_from_id(ty, [x + dx, y + dy, z + dz], yaw);
                let mob = self.entities.mob_mut(slot);
                mob.age = mob.ty.hooks.baby_age;
                (hatching.settle)(mob, at);
                if let Some(sound) = hatching.cry {
                    self.attached_sound(slot, sound, play::SoundSource::Blocks as i32, 1., None);
                }
                continue;
            }
            let mut across = || self.rng.next_f64().clamp(0.2, 0.8);
            let pos = [x + across(), y - 0.5, z + across()];
            let yaw = 1. + self.rng.below(360) as f32;
            let slot = self.spawn_from_id(ty, pos, yaw);
            persist(self.entities.mob_mut(slot));
        }
    }

    /// Replaces a larva that has come of age, keeping its name and place.
    pub(super) fn grow_up(&mut self, slot: Slot) -> bool {
        let mob = self.entities.mob(slot);
        let Some((adult, age, sound)) = mob.ty.hooks.swimmer.and_then(|kind| kind.adult) else {
            return false;
        };
        if mob.age < age || mob.health <= 0. {
            return false;
        }
        let (pos, yaw) = (mob.pos, mob.yaw);
        let Some(ty) =
            EntityTypeId::from_name(adult).and_then(|id| self.world.mob_registry().get(id))
        else {
            return false;
        };
        let (_, silent, converted) = self.convert_mob(slot, adult, false);
        let mut grown = Mob::new(ty, 0, pos);
        let biome = self.world.biome(pos.map(|v| v.floor() as i32));
        grown.set_biome_variant(biome);
        let adult = self.entities.mob_mut(converted);
        adult.variant = grown.variant;
        adult.yaw = yaw;
        persist(adult);
        if !silent {
            self.entity_sound(sound, pos, 0.15, 1.);
        }
        true
    }

    pub(super) fn feed_larva(&mut self, player: usize, slot: Slot, off_hand: bool, item: ItemId) {
        let mob = self.entities.mob_mut(slot);
        let Some((_, age, _)) = mob.ty.hooks.swimmer.and_then(|kind| kind.adult) else {
            return;
        };
        if !mob.ty.is_food(item) || mob.flags.age_locked() || mob.health <= 0. {
            return;
        }
        // A tenth of the time left, in whole seconds.
        let seconds = ((age - mob.age).max(0) / 20) as f32;
        mob.age += (seconds * 0.1) as i32 * 20;
        self.players[player].statistics.used(item);
        if self.players[player].game_mode != GameMode::Creative {
            self.players[player].inventory.consume(off_hand, 1);
        }
        self.send_growth_particle(slot);
    }
}

fn persist(mob: &mut Mob) {
    Arc::make_mut(mob.extra.get_or_insert_with(Default::default))
        .insert("PersistenceRequired", true);
}

#[cfg(test)]
pub(super) mod tests;
