//! Armour stands: living entities that hold still. A plain one owns no heap;
//! its gear and any part turned from the default pose are boxed on first use.
use std::sync::Arc;

use glowberry_data::{Aabb, block, tags};
use glowberry_nbt::Compound;
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{
    attributes,
    current::Immersion,
    mob::{FLOAT_DEPTH, sink},
    physics::{self, BlockContact, BubbleSurfaces, Terrain},
};
use crate::{effects::Effects, vitals::Landing};

pub const NAME: &str = "minecraft:armor_stand";

/// NBT names in network slot order.
pub const SLOTS: [&str; 8] = [
    "mainhand", "offhand", "feet", "legs", "chest", "head", "body", "saddle",
];
pub const MAIN_HAND: usize = 0;
pub const OFF_HAND: usize = 1;
pub const FEET: usize = 2;
pub const LEGS: usize = 3;
pub const CHEST: usize = 4;
pub const HEAD: usize = 5;

/// NBT names of the parts in metadata order, with their resting angles.
pub const PARTS: [(&str, [f32; 3]); 6] = [
    ("Head", [0.0; 3]),
    ("Body", [0.0; 3]),
    ("LeftArm", [-10.0, 0.0, -10.0]),
    ("RightArm", [-15.0, 0.0, 10.0]),
    ("LeftLeg", [-1.0, 0.0, -1.0]),
    ("RightLeg", [1.0, 0.0, 1.0]),
];

const HEALTH: f32 = 20.0;
const GRAVITY: f64 = 0.08;
const FULL_AIR: i16 = 300;

/// Everything about a stand that is on or off.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Flags(u16);

impl Flags {
    pub const FIRE_VISIBLE: Self = Self(2);
    // The next four are the bits clients are sent.
    pub const SMALL: Self = Self(1);
    pub const ARMS: Self = Self(4);
    pub const NO_BASE: Self = Self(8);
    pub const MARKER: Self = Self(16);
    pub const INVISIBLE: Self = Self(32);
    pub const INVULNERABLE: Self = Self(64);
    pub const SILENT: Self = Self(128);
    pub const NO_GRAVITY: Self = Self(256);
    pub const GROUNDED: Self = Self(512);
    pub const SENT_GROUNDED: Self = Self(1024);
    /// Metadata waiting to go out.
    pub const DIRTY: Self = Self(2048);
    /// Movement that can't wait for its turn.
    pub const URGENT: Self = Self(4096);
    pub const WET: Self = Self(8192);
    pub const BOOTS_CHANGED: Self = Self(16_384);
    pub const REMOVED: Self = Self(32_768);

    const CLIENT: u16 = 1 | 4 | 8 | 16;

    pub fn client(self) -> u8 {
        (self.0 & Self::CLIENT) as u8
    }
}

#[derive(Clone)]
pub struct Stand {
    pub uuid: u128,
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub fall: f64,
    gravity: f64,
    pub sent_pos: [f64; 3],
    pub sent_vel: [f32; 3],
    pub effects: Effects,
    worn: Option<Box<[ItemStack; SLOTS.len()]>>,
    pose: Option<Box<[[f32; 3]; PARTS.len()]>>,
    pub extra: Option<Arc<Compound>>,
    /// The blocks around a stand that has settled. While they stay the
    /// same a tick has nothing to do.
    rest: Option<std::num::NonZeroU64>,
    pub id: i32,
    pub vehicle: i32,
    pub ticks: u32,
    pub health: f32,
    /// `DisabledSlots`, as saved.
    pub disabled: i32,
    pub yaw: f32,
    pub pitch: f32,
    scale: f32,
    step_distance: f32,
    /// Game tick of the last survival hit. A second soon after breaks it.
    pub hit_tick: u32,
    pub fire: i16,
    pub air: i16,
    pub portal_cooldown: u16,
    flags: Flags,
    pub sent_angles: [u8; 2],
    pub frozen_ticks: u8,
    pub death_ticks: u8,
}

const _: () = assert!(size_of::<Stand>() <= 208);

/// What a movement tick asks of the game.
#[derive(Default)]
pub struct Moved {
    pub landing: Option<Landing>,
    pub stepped: bool,
    /// It has gone as far through water.
    pub swam: bool,
    pub bounced: bool,
    pub bubbles: BubbleSurfaces,
}

impl Stand {
    pub fn new(uuid: u128, pos: [f64; 3], yaw: f32) -> Self {
        Self {
            uuid,
            pos,
            vel: [0.0; 3],
            fall: 0.0,
            gravity: GRAVITY,
            sent_pos: pos,
            sent_vel: [0.0; 3],
            effects: Effects::default(),
            worn: None,
            pose: None,
            extra: None,
            rest: None,
            id: 0,
            vehicle: 0,
            ticks: 0,
            health: HEALTH,
            disabled: 0,
            yaw,
            pitch: 0.0,
            scale: 1.0,
            step_distance: 0.0,
            hit_tick: 0,
            fire: 0,
            air: FULL_AIR,
            portal_cooldown: 0,
            flags: Flags::default(),
            sent_angles: [0; 2],
            frozen_ticks: 0,
            death_ticks: 0,
        }
    }

    pub fn is(&self, flag: Flags) -> bool {
        self.flags.0 & flag.0 != 0
    }

    pub fn set(&mut self, flag: Flags, on: bool) {
        if on {
            self.flags.0 |= flag.0;
        } else {
            self.flags.0 &= !flag.0;
        }
    }

    pub fn client_flags(&self) -> u8 {
        self.flags.client()
    }

    /// Reads and clears a flag.
    pub fn take(&mut self, flag: Flags) -> bool {
        let was = self.is(flag);
        self.set(flag, false);
        was
    }

    /// Takes what an edit changed between two readings of its saved data.
    pub fn become_edited(&mut self, old: &Self, new: Self, dressed: bool) {
        const SAVED: u16 = Flags::CLIENT
            | Flags::INVISIBLE.0
            | Flags::INVULNERABLE.0
            | Flags::SILENT.0
            | Flags::NO_GRAVITY.0
            | Flags::GROUNDED.0;
        self.flags.0 ^= (old.flags.0 ^ new.flags.0) & SAVED;
        macro_rules! take {
            ($($field:ident),*) => {
                $(if old.$field != new.$field {
                    self.$field = new.$field;
                })*
            };
        }
        if dressed {
            for slot in 0..6 {
                if !crate::inventory::same_stack(self.worn(slot), new.worn(slot)) {
                    self.effects.edit_gear(slot);
                }
            }
            self.worn = new.worn;
            self.set(Flags::BOOTS_CHANGED, true);
        }
        take!(
            pos,
            vel,
            fall,
            pose,
            health,
            disabled,
            yaw,
            pitch,
            fire,
            air,
            portal_cooldown,
            frozen_ticks,
            death_ticks
        );
        let saved = |effects: &Effects| {
            let mut nbt = Compound::new();
            effects.save(&mut nbt);
            nbt
        };
        if saved(&old.effects) != saved(&new.effects) {
            self.effects.edit_saved(new.effects);
        }
        super::edit::merge(&mut self.extra, &old.extra, &new.extra);
        self.read_attributes();
        self.set(Flags::URGENT, true);
        self.wake();
    }

    /// Makes the next tick look at everything again.
    pub fn wake(&mut self) {
        if self.resting() {
            self.rest = None;
        }
    }

    // A caught stand cannot sleep. Reserve two values of the surroundings
    // hash for the next move, keeping the stand at 208 bytes.
    pub fn resting(&self) -> bool {
        self.rest.is_some_and(|hash| hash.get() > 2)
    }

    pub(super) fn snare(&self) -> physics::Snare {
        match self.rest.map(std::num::NonZeroU64::get) {
            Some(1) => physics::Snare::Web,
            Some(2) => physics::Snare::Powder,
            _ => physics::Snare::Free,
        }
    }

    pub(super) fn set_snare(&mut self, snare: physics::Snare) {
        self.rest = std::num::NonZeroU64::new(match snare {
            physics::Snare::Web => 1,
            physics::Snare::Powder => 2,
            physics::Snare::Free => 0,
        });
    }

    pub fn removed(&self) -> bool {
        self.is(Flags::REMOVED)
    }

    pub fn grounded(&self) -> bool {
        self.is(Flags::GROUNDED)
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Clicks and hits scale with the body.
    pub fn body_scale(&self) -> f64 {
        let half = if self.is(Flags::SMALL) { 0.5 } else { 1.0 };
        f64::from(self.scale) * half
    }

    /// Width and height.
    pub fn dimensions(&self) -> [f64; 2] {
        if self.is(Flags::MARKER) {
            return [0.0; 2];
        }
        let scale = self.body_scale() as f32;
        [f64::from(0.5 * scale), f64::from(1.975 * scale)]
    }

    pub fn bounds(&self) -> Aabb {
        let [width, height] = self.dimensions();
        let ([x, y, z], half) = (self.pos, width * 0.5);
        Aabb {
            min: [x - half, y, z - half],
            max: [x + half, y + height, z + half],
        }
    }

    pub fn eye(&self) -> [f64; 3] {
        let share = if self.is(Flags::SMALL) { 0.5 } else { 0.9 };
        let [x, y, z] = self.pos;
        [x, y + self.dimensions()[1] * share, z]
    }

    pub fn worn(&self, slot: usize) -> &ItemStack {
        const EMPTY: &ItemStack = &ItemStack::EMPTY;
        self.worn.as_ref().map_or(EMPTY, |worn| &worn[slot])
    }

    pub fn wear(&mut self, slot: usize, stack: ItemStack) -> ItemStack {
        if self.worn.is_none() && stack.is_empty() {
            return stack;
        }
        if slot == FEET {
            self.set(Flags::BOOTS_CHANGED, true);
        }
        self.wake();
        let worn = self.worn.get_or_insert_with(Default::default);
        let before = std::mem::replace(&mut worn[slot], stack);
        if worn.iter().all(ItemStack::is_empty) {
            self.worn = None;
        }
        before
    }

    /// Filled slots in network order.
    pub fn gear(&self) -> impl Iterator<Item = (usize, &ItemStack)> {
        self.worn
            .iter()
            .flat_map(|worn| worn.iter().enumerate())
            .filter(|(_, stack)| !stack.is_empty())
    }

    pub fn part(&self, part: usize) -> [f32; 3] {
        self.pose.as_ref().map_or(PARTS[part].1, |pose| pose[part])
    }

    pub fn turn(&mut self, part: usize, angles: [f32; 3]) {
        if self.part(part) == angles {
            return;
        }
        let pose = self
            .pose
            .get_or_insert_with(|| Box::new(PARTS.map(|(_, angles)| angles)));
        pose[part] = angles;
        if pose.iter().zip(PARTS).all(|(a, (_, b))| *a == b) {
            self.pose = None;
        }
    }

    /// Parts turned away from the default pose.
    pub fn turned(&self) -> impl Iterator<Item = (usize, [f32; 3])> {
        self.pose
            .iter()
            .flat_map(|pose| pose.iter().copied().enumerate())
            .filter(|&(part, angles)| angles != PARTS[part].1)
    }

    /// A saved attribute with its modifiers.
    pub fn attribute(&self, name: &str, default: f64) -> f64 {
        let Some(entry) = attributes::entry(self.extra.as_deref(), name) else {
            return default;
        };
        let base = attributes::base(entry).unwrap_or(default);
        attributes::value(name, base, || attributes::modifiers(Some(entry)))
    }

    /// See [`crate::vitals::Landing::damage`].
    pub fn fall_care(&self) -> [f64; 2] {
        let boost = f64::from(self.effects.level("minecraft:jump_boost"));
        [
            self.attribute("minecraft:safe_fall_distance", 3.) + boost,
            self.attribute("minecraft:fall_damage_multiplier", 1.),
        ]
    }

    /// What a stand starts with. Players have a few more.
    pub fn default_attribute(name: &str) -> Option<f64> {
        Some(match name {
            "minecraft:max_health" => f64::from(HEALTH),
            "minecraft:gravity" => GRAVITY,
            "minecraft:step_height" | "minecraft:waypoint_transmit_range" => 0.,
            "minecraft:movement_speed" => 0.7,
            "minecraft:attack_damage"
            | "minecraft:attack_speed"
            | "minecraft:block_break_speed"
            | "minecraft:block_interaction_range"
            | "minecraft:luck"
            | "minecraft:mining_efficiency"
            | "minecraft:sneaking_speed"
            | "minecraft:submerged_mining_speed"
            | "minecraft:sweeping_damage_ratio"
            | "minecraft:waypoint_receive_range" => return None,
            _ => attributes::player_base(name)?,
        })
    }

    pub fn change_attribute(&mut self, name: &str, change: attributes::Change<'_>) {
        let base = Self::default_attribute(name).unwrap_or_default();
        let mut extra = self.extra.take().unwrap_or_default();
        attributes::change(Arc::make_mut(&mut extra), name, base, change);
        self.extra = (!extra.is_empty()).then_some(extra);
        self.read_attributes();
    }

    /// Keeps the attributes a tick needs beside the pose instead of
    /// searching the saved list for them.
    pub fn read_attributes(&mut self) {
        self.scale = self.attribute("minecraft:scale", 1.0) as f32;
        self.gravity = self.attribute("minecraft:gravity", GRAVITY);
    }

    pub fn max_health(&self) -> f32 {
        let base = self.attribute("minecraft:max_health", f64::from(HEALTH));
        self.effects.health_with_boost(base) as f32
    }

    pub fn max_absorption(&self) -> f32 {
        let base = self.attribute("minecraft:max_absorption", 0.);
        self.effects.absorption_cap(base)
    }

    pub fn glowing(&self) -> bool {
        self.extra_flag("Glowing")
    }

    pub fn extra_flag(&self, key: &str) -> bool {
        self.extra
            .as_ref()
            .is_some_and(|extra| extra.bool(key) == Some(true))
    }

    /// Fire Protection cuts the time a stand burns for.
    pub fn ignite(&mut self, ticks: i16) {
        let reduction: f64 = self
            .gear()
            .map(|(slot, stack)| {
                crate::enchantments::attribute_value(
                    stack,
                    1 << slot,
                    "minecraft:burning_time",
                    1.0,
                ) - 1.0
            })
            .sum();
        let ticks = (f64::from(ticks) * (1.0 + reduction).max(0.0)).ceil() as i16;
        if ticks > self.fire {
            self.set_fire(ticks);
        }
    }

    pub fn set_fire(&mut self, ticks: i16) {
        if (self.fire > 0) != (ticks > 0) {
            self.set(Flags::DIRTY, true);
        }
        self.fire = ticks;
        self.wake();
    }

    /// A blow pushes a stand as it pushes a mob.
    pub fn knockback(&mut self, [x, z]: [f64; 2], strength: f64) {
        let length = x.hypot(z);
        if strength <= 0.0 || length < 1.0e-5 {
            return;
        }
        self.vel[0] = self.vel[0] * 0.5 + x * strength / length;
        self.vel[2] = self.vel[2] * 0.5 + z * strength / length;
        if self.grounded() {
            self.vel[1] = (self.vel[1] * 0.5 + strength).min(0.4);
        }
        self.set(Flags::URGENT, true);
        self.wake();
    }

    /// How much of a push the gear lets through.
    pub fn knockback_scale(&self) -> f64 {
        let resistance: f64 = self
            .gear()
            .filter(|(slot, _)| (FEET..=HEAD).contains(slot))
            .map(|(_, stack)| f64::from(stack.item().knockback_resistance()))
            .sum();
        1.0 - resistance.min(1.0)
    }

    pub fn push(&mut self, impulse: [f64; 3]) {
        for (speed, extra) in self.vel.iter_mut().zip(impulse) {
            *speed += extra;
        }
        self.set(Flags::URGENT, true);
        self.wake();
    }

    /// How fast it falls a tick after standing still.
    pub fn pull(&self) -> f64 {
        if self.stays_put() {
            0.0
        } else {
            self.gravity * f64::from(0.98_f32)
        }
    }

    /// A piston has moved it.
    pub fn pushed(&mut self, grounded: bool) {
        self.set(Flags::GROUNDED, grounded);
        self.wake();
    }

    pub fn stays_put(&self) -> bool {
        self.is(Flags::MARKER) || self.is(Flags::NO_GRAVITY)
    }

    /// Moves by last tick's velocity, then works out the next. `around` holds
    /// the fluids it stands in and `climbing` whether the feet are on a
    /// ladder.
    pub fn advance(
        &mut self,
        world: &dyn Terrain,
        around: &Immersion,
        climbing: impl Fn([f64; 3]) -> bool,
    ) -> Moved {
        let mut result = Moved::default();
        let wet = around.water().is_some();
        around.carry(&mut self.vel);
        // Far enough back to reach whatever it slid off in the last tick.
        let slide = self.vel.map(|v| v * 2.);
        for speed in &mut self.vel {
            if speed.abs() < 0.003 {
                *speed = 0.0;
            }
        }
        let [x, y, z] = self.pos;
        let lava = around.lava().filter(|_| !wet);
        let grip = (!wet && lava.is_none() && self.grounded()).then(|| {
            physics::footing(world, &self.bounds(), Some(slide), 0.01)
                .block()
                .data()
                .friction
        });
        let levitation = self.effects.level("minecraft:levitation");
        let slow = self.effects.level("minecraft:slow_falling") > 0;
        if climbing(self.pos) && !wet && lava.is_none() {
            for axis in [0, 2] {
                self.vel[axis] = self.vel[axis].clamp(-0.15, 0.15);
            }
            self.vel[1] = self.vel[1].max(-0.15);
        }
        let bounds = self.bounds();
        let mut wanted = self.vel;
        // The last of these a body is in sets the pace, then stops it dead.
        let drag = match self.snare() {
            physics::Snare::Web => {
                let [x, y, _] = self.effects.web_motion([1.; 3]);
                Some([x, y])
            }
            physics::Snare::Powder => Some([f64::from(0.9_f32), 1.5]),
            physics::Snare::Free => world
                .in_berry_bush(bounds)
                .then_some([f64::from(0.8_f32), 0.75]),
        };
        if let Some([across, down]) = drag {
            wanted = [wanted[0] * across, wanted[1] * down, wanted[2] * across];
            self.vel = wanted;
        }
        let moved = physics::collide_body(world, &bounds, wanted, self.fall, false);
        let landed = moved.landed(wanted[1]);
        self.pos = std::array::from_fn(|axis| self.pos[axis] + moved.delta[axis]);
        for axis in 0..3 {
            if drag.is_some() || moved.collided[axis] {
                self.vel[axis] = 0.0;
            }
        }
        self.set(Flags::GROUNDED, landed);
        let [dx, dy, dz] = moved.delta;
        self.step_distance += if climbing(self.pos) {
            dx.hypot(dz).hypot(dy)
        } else {
            dx.hypot(dz)
        } as f32;
        let holding = climbing(self.pos);
        // Water breaks a fall as soon as the stand reaches it.
        let splashed = (dy < 0.0 || self.fall > 0.0)
            && Immersion::splashes(world, bounds, moved.delta, wanted);
        let descent = if splashed { 0.0 } else { dy };
        if wet
            || splashed
            || slow
            || levitation > 0
            || holding
            || self.fall > 0.0 && world.in_berry_bush(self.bounds())
        {
            self.fall = 0.0;
        }
        if landed {
            let distance = std::mem::take(&mut self.fall) + (-descent).max(0.0);
            let rule = world.landing_rule(physics::footing(
                world,
                &self.bounds(),
                Some(moved.delta),
                physics::CONTACT,
            ));
            if distance > 0.0 {
                result.landing = Some(Landing { distance, rule });
            }
            let gravity = if slow { 0.01 } else { self.gravity };
            if drag.is_none() && wanted[1] <= -gravity {
                let rebound = rule.rebound(wanted[1], dy, gravity);
                if rebound > 0.0 {
                    self.vel[1] = rebound;
                    result.bounced = true;
                }
            }
        } else if descent < 0.0 && !wet {
            self.fall -= descent;
        }
        if around.lava().is_some() {
            self.fall *= 0.5;
        }
        if self.step_distance >= 1.0 / 0.6 && (landed || holding) {
            self.step_distance %= 1.0 / 0.6;
            result.stepped = !wet;
        } else if self.step_distance >= 1.0 / 0.6 && wet {
            self.step_distance %= 1.0 / 0.6;
            result.swam = true;
        }
        let falling = self.vel[1] <= 0.0;
        let friction = if wet {
            self.vel[1] = sink(self.vel[1] * f64::from(0.8_f32), self.gravity, falling);
            f64::from(0.8_f32)
        } else if let Some(depth) = lava {
            // Near the surface it retains more of its vertical speed.
            if depth > FLOAT_DEPTH || self.dimensions()[1] < FLOAT_DEPTH {
                self.vel[1] *= 0.5;
            } else {
                self.vel[1] = sink(self.vel[1] * f64::from(0.8_f32), self.gravity, falling);
            }
            self.vel[1] -= self.gravity / 4.0;
            0.5
        } else {
            if levitation > 0 {
                self.vel[1] += (0.05 * f64::from(levitation) - self.vel[1]) * 0.2;
            } else {
                self.vel[1] -= if slow && self.vel[1] <= 0.0 {
                    self.gravity.min(0.01)
                } else {
                    self.gravity
                };
            }
            self.vel[1] *= f64::from(0.98_f32);
            f64::from(grip.unwrap_or(1.0) * 0.91_f32)
        };
        let mut across = friction;
        let factor = physics::grip(world, self.pos, || {
            let landed = landed.then_some(moved.delta);
            physics::footing(world, &self.bounds(), landed, physics::REACH)
        });
        if factor != 1.0 {
            let efficiency = self.effects.location_efficiency().clamp(0.0, 1.0);
            across *= f64::from(factor + (1.0 - factor) * efficiency);
        }
        self.vel[0] *= across;
        self.vel[2] *= across;
        let contact = BlockContact::apply(
            world,
            self.bounds(),
            [moved.delta, wanted],
            landed,
            &mut self.vel,
        );
        let mut snare = contact.snare;
        if snare == physics::Snare::Powder
            && (landed
                || world.landing_rule(world.block(super::mob::block_at(self.pos)))
                    != crate::block::LandingRule::Powder)
        {
            snare = physics::Snare::Free;
        }
        self.set_snare(snare);
        if contact.slid || snare != physics::Snare::Free {
            self.fall = -moved.delta[1];
        }
        if contact.submerged {
            self.fall = 0.0;
        }
        result.bubbles = contact.surfaces;
        debug_assert!(self.pos.iter().all(|v| v.is_finite()), "{x} {y} {z}");
        result
    }

    /// Whether the last tick changed nothing, so the next would not either.
    /// `before` is the position and velocity it started from.
    pub fn settle(&mut self, world: &dyn Terrain, before: ([f64; 3], [f64; 3])) {
        let still = before == (self.pos, self.vel)
            && (self.grounded() || self.stays_put())
            // What a piston moves can hold it up from a block away.
            && world.piston_world().is_none_or(|world| world.moving_blocks.is_empty())
            && self.fire <= 0
            && self.air == FULL_AIR
            && self.frozen_ticks == 0
            && self.portal_cooldown == 0
            && self.health > 0.0
            && self.vehicle == 0
            && self.effects.iter().next().is_none()
            && !crate::inventory::is_enchanted(self.worn(FEET));
        if self.snare() != physics::Snare::Free {
            return;
        }
        self.rest = if still {
            self.surroundings(world).filter(|hash| hash.get() > 2)
        } else {
            None
        };
    }

    /// Whether a settled stand can skip this tick.
    pub fn undisturbed(&mut self, world: &dyn Terrain) -> bool {
        if !self.resting() {
            return false;
        }
        if self.rest == self.surroundings(world) {
            return true;
        }
        self.wake();
        false
    }

    /// Folds the blocks a stand touches or stands on into one number, unless
    /// one of them acts on the stand without changing.
    fn surroundings(&self, world: &dyn Terrain) -> Option<std::num::NonZeroU64> {
        fold_blocks(world, self.bounds(), |state, inside| {
            inside && (acts_inside(state) || world.acts_inside(state)) || acts_underfoot(state)
        })
    }
}

/// Folds the blocks a body touches or stands on into one number, unless one of
/// them `acts` on it. That is asked with whether the body is in the block.
pub(super) fn fold_blocks(
    world: &dyn Terrain,
    bounds: Aabb,
    acts: impl Fn(glowberry_data::BlockState, bool) -> bool,
) -> Option<std::num::NonZeroU64> {
    let [x0, y0, z0] = bounds.min.map(|v| v.floor() as i32);
    let [x1, y1, z1] = bounds.max.map(|v| v.floor() as i32);
    // A fence reaches half a block into the cell above it.
    let floor = (bounds.min[1] - 0.500_001).floor() as i32;
    let mut hash = 0_u64;
    for x in x0..=x1 {
        for z in z0..=z1 {
            for y in floor.min(y0)..=y1 {
                let state = world.block(BlockPos::new(x, y, z));
                if acts(state, y >= y0) {
                    return None;
                }
                hash = fold(hash, u64::from(state.0));
            }
        }
    }
    std::num::NonZeroU64::new(hash | 1 << 63)
}

pub(super) fn fold(hash: u64, value: u64) -> u64 {
    let hash = (hash ^ value).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    hash ^ hash >> 29
}

/// How much a body slows down across and up in the blocks it is stuck in.
pub(super) fn acts_inside(state: glowberry_data::BlockState) -> bool {
    if state == block::AIR {
        return false;
    }
    let id = state.block().0;
    !state.data().fluid.is_empty()
        || tags::block::FIRE.contains(id)
        || tags::block::CAMPFIRES.contains(id)
        || tags::block::PORTALS.contains(id)
        || tags::block::CAULDRONS.contains(id)
        || [
            block::COBWEB,
            block::POWDER_SNOW,
            block::SWEET_BERRY_BUSH,
            block::HONEY_BLOCK,
        ]
        .iter()
        .any(|other| other.block() == state.block())
}

pub(super) fn acts_underfoot(state: glowberry_data::BlockState) -> bool {
    let id = state.block().0;
    tags::block::SHULKER_BOXES.contains(id)
        || [block::MOVING_PISTON, block::TURTLE_EGG]
            .iter()
            .any(|other| other.block() == state.block())
}
