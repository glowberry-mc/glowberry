//! Mounts keep their coat, markings, temper and temporary movement state inline.
//! The saved compound holds ownership, equipment and sparse pack contents.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Horse,
    Donkey,
    Mule,
    Zombie,
    Skeleton,
    Llama,
    Trader,
    Camel,
    Husk,
}
use Kind::*;

impl Kind {
    pub const fn camel(self) -> bool {
        matches!(self, Camel | Husk)
    }
    pub fn equine(self) -> bool {
        matches!(self, Horse | Donkey | Mule | Zombie | Skeleton)
    }
    pub fn llama(self) -> bool {
        matches!(self, Llama | Trader)
    }
    pub fn pack(self) -> bool {
        self.chest_sound().is_some()
    }
    pub fn chest_sound(self) -> Option<&'static str> {
        match self {
            Donkey => Some("minecraft:entity.donkey.chest"),
            Mule => Some("minecraft:entity.mule.chest"),
            Llama | Trader => Some("minecraft:entity.llama.chest"),
            _ => None,
        }
    }
    /// Healing, seconds of growth and temper for an accepted feed.
    pub fn meal(self, item: glowberry_data::ItemId) -> (f32, i32, u8) {
        match item.name() {
            "minecraft:hay_block" if self.llama() => (10., 90, 6),
            "minecraft:wheat" if self.llama() => (2., 10, 3),
            "minecraft:hay_block" => (20., 180, 0),
            "minecraft:sugar" => (1., 30, 3),
            "minecraft:apple" | "minecraft:carrot" => (3., 60, 3),
            "minecraft:golden_carrot" => (4., 60, 5),
            "minecraft:golden_apple" | "minecraft:enchanted_golden_apple" => (10., 240, 10),
            "minecraft:cactus" | "minecraft:rabbit_foot" => (2., 10, 0),
            _ => (2., 20, 3),
        }
    }

    pub fn breeding_food(self, item: glowberry_data::ItemId) -> bool {
        match self {
            Camel => true,
            Llama | Trader => item.name() == "minecraft:hay_block",
            Horse | Donkey | Mule => tags::item::HORSE_TEMPT_ITEMS.contains(item.0),
            _ => false,
        }
    }

    pub fn max_temper(self) -> u32 {
        if self.llama() { 30 } else { 100 }
    }
    pub fn jump(self) -> f64 {
        if self.pack() {
            0.5
        } else if self.camel() {
            0.42_f32 as f64
        } else {
            0.7
        }
    }
}

pub fn pack_item(item: glowberry_data::ItemId) -> bool {
    item.name() == "minecraft:chest"
}

pub fn tame(mob: &Mob) -> bool {
    mob.ty.hooks.mount.is_some_and(Kind::camel)
        || mob.ty.riding.swims() && companions::owner(mob).is_some()
        || mob
            .extra
            .as_ref()
            .is_some_and(|n| n.bool("Tame") == Some(true))
}
/// Whether it has a place for a saddle, or armour on its body, as it is now.
pub fn bears(mob: &Mob, slot: &str) -> bool {
    if mob.ty.riding.swims() {
        return companions::owner(mob).is_some();
    }
    slot != "saddle"
        || match mob.ty.hooks.mount {
            Some(Donkey | Mule) => tame(mob) && mob.age >= 0,
            None | Some(Camel) => mob.ty.riding.saddle.is_none() || mob.age >= 0,
            _ => true,
        }
}
pub fn columns(mob: &Mob) -> u8 {
    if !mob
        .extra
        .as_ref()
        .is_some_and(|n| n.bool("ChestedHorse") == Some(true))
    {
        return 0;
    }
    match mob.ty.hooks.mount {
        Some(Llama | Trader) => mob.state[1].clamp(1, 5),
        Some(Donkey | Mule) => 5,
        _ => 0,
    }
}
pub fn sitting(mob: &Mob) -> bool {
    mob.ty.hooks.mount.is_some_and(Kind::camel) && pose(mob) < 0
}
pub fn pose(mob: &Mob) -> i64 {
    mob.extra
        .as_ref()
        .and_then(|n| n.long("LastPoseTick"))
        .unwrap_or(0)
}
pub fn metadata(mob: &Mob, values: &mut Metadata<'_>) {
    let kind = mob.ty.hooks.mount.unwrap();
    let mut flags = if tame(mob) { 2 } else { 0 };
    if kind == Horse && rearing(mob) {
        flags |= 32;
    }
    values.push((18, EntityData::Byte(flags)));
    if kind.pack() {
        values.push((19, EntityData::Bool(columns(mob) > 0)));
    }
    if kind.llama() {
        values.push((20, EntityData::VarInt(mob.state[1].into())));
        values.push((21, EntityData::VarInt(mob.variant.into())));
    } else if kind == Horse {
        values.push((
            19,
            EntityData::VarInt(i32::from(mob.variant) | i32::from(mob.voice) << 8),
        ));
    } else if kind.camel() {
        use glowberry_protocol::packets::{entity::EntityPose, play::ENTITY_POSE};
        values.push((
            ENTITY_POSE,
            EntityData::Pose(if sitting(mob) {
                EntityPose::Sitting
            } else {
                EntityPose::Standing
            }),
        ));
        values.push((19, EntityData::Bool(mob.state[2] > 45)));
        values.push((20, EntityData::VarLong(pose(mob))));
    }
}

fn read(mob: &mut Mob, key: &str, value: &Tag) -> bool {
    let v = value.as_int().unwrap_or(0);
    match key {
        "Temper" => mob.state[0] = v.clamp(0, 100) as u8,
        "Strength" if mob.ty.hooks.mount.is_some_and(Kind::llama) => {
            mob.state[1] = v.clamp(1, 5) as u8
        }
        "Variant" if matches!(mob.ty.hooks.mount, Some(Horse | Trader | Llama)) => {
            mob.variant = v as u8;
            mob.voice = (v >> 8) as u8;
        }
        // Vanilla saves these flags on every mount. A false one means the
        // default, so dropping it keeps wild mounts free of a saved compound.
        "Tame" | "ChestedHorse" | "Bred" | "EatingHaystack" if value.as_byte() == Some(0) => {}
        _ => return false,
    }
    true
}
fn write(mob: &Mob, nbt: &mut Compound) {
    let kind = mob.ty.hooks.mount.unwrap();
    nbt.insert("Temper", i32::from(mob.state[0]));
    nbt.insert("Tame", tame(mob));
    if columns(mob) > 0 && !nbt.contains("Items") {
        nbt.insert("Items", Tag::list(Vec::<Tag>::new()));
    }
    if kind.llama() {
        nbt.insert("Strength", i32::from(mob.state[1]));
        nbt.insert("Variant", i32::from(mob.variant));
    } else if kind == Horse {
        nbt.insert(
            "Variant",
            i32::from(mob.variant) | i32::from(mob.voice) << 8,
        );
    }
}

/// NaN marks a base the mount did not roll. Keep the original doubles for saves.
#[derive(Clone)]
pub(crate) struct Bases {
    health: f64,
    speed: f64,
    jump: f64,
}

impl Bases {
    pub const EMPTY: Self = Self {
        health: f64::NAN,
        speed: f64::NAN,
        jump: f64::NAN,
    };

    pub fn entries(&self) -> impl Iterator<Item = (&'static str, f64)> {
        [
            ("minecraft:max_health", self.health),
            ("minecraft:movement_speed", self.speed),
            ("minecraft:jump_strength", self.jump),
        ]
        .into_iter()
        .filter(|(_, value)| !value.is_nan())
    }

    pub fn get(&self, name: &str) -> Option<f64> {
        let value = match name {
            "minecraft:max_health" => self.health,
            "minecraft:movement_speed" => self.speed,
            "minecraft:jump_strength" => self.jump,
            _ => return None,
        };
        (!value.is_nan()).then_some(value)
    }

    pub fn read(&mut self, attr: &Compound) -> Option<()> {
        let field = match attr.str("id")? {
            "minecraft:max_health" => &mut self.health,
            "minecraft:movement_speed" => &mut self.speed,
            "minecraft:jump_strength" => &mut self.jump,
            _ => return None,
        };
        if attr.len() != 2 || !field.is_nan() {
            return None;
        }
        let Tag::Double(value) = attr.get("base")? else {
            return None;
        };
        *field = value.is_finite().then_some(*value)?;
        Some(())
    }
}

pub(crate) fn start_pose(mob: &mut Mob, now: i64) {
    if mob.ty.hooks.mount.is_some_and(Kind::camel)
        && !mob
            .extra
            .as_ref()
            .is_some_and(|n| n.contains("LastPoseTick"))
    {
        // A negative clock denotes sitting, even in a world younger than 53 ticks.
        std::sync::Arc::make_mut(mob.extra.get_or_insert_with(Default::default))
            .insert("LastPoseTick", (now - 53).max(0));
    }
}

/// A group shares a coat. Each member rolls its own markings and attributes.
pub fn generate<B: glowberry_features::random::Bits>(
    mob: &mut Mob,
    coat: &mut Option<u8>,
    rng: &mut glowberry_features::random::Random<B>,
) {
    let Some(kind) = mob.ty.hooks.mount else {
        return;
    };
    if kind == Horse {
        mob.variant = *coat.get_or_insert_with(|| rng.below(7) as u8);
        mob.voice = rng.below(5) as u8;
    }
    if kind.llama() {
        let cap = if rng.next_f32() < 0.04 { 5 } else { 3 };
        mob.state[1] = 1 + rng.below(cap) as u8;
        mob.variant = *coat.get_or_insert_with(|| rng.below(4) as u8);
    }
    if kind.camel() {
        return;
    }
    let mut bases = Bases::EMPTY;
    if kind.pack() || kind == Horse {
        bases.health = f64::from(15 + rng.below(8) + rng.below(9));
    }
    let mut sum = || rng.next_f64() + rng.next_f64() + rng.next_f64();
    match kind {
        Horse => {
            bases.speed = 0.1125 + sum() * 0.075;
            bases.jump = 0.4 + sum() * 0.2;
        }
        Zombie => {
            bases.jump = 0.5 + sum() / 15.;
            // Fitted to the eight natural encounters in the spawn recording.
            bases.speed = (9. + sum()) * 0.023719165171235;
        }
        Skeleton => bases.jump = 0.4 + sum() * 0.2,
        _ => {}
    }
    mob.data = Some(Box::new(bases));
    mob.health = mob.max_health();
}

fn offspring(child: &mut Mob, a: &Mob, b: &Mob, _: u16, rng: &mut Rng) {
    let kind = child.ty.hooks.mount.unwrap();
    if kind.camel() {
        return;
    }
    if kind.llama() {
        let max = a.state[1].max(b.state[1]).max(1);
        child.state[1] = (1 + rng.below(max.into()) as u8 + u8::from(rng.next_f32() < 0.03)).min(5);
        child.variant = if rng.below(2) == 0 {
            a.variant
        } else {
            b.variant
        };
    }
    if kind == Horse {
        child.variant = match rng.below(9) {
            0..=3 => a.variant,
            4..=7 => b.variant,
            _ => rng.below(7) as u8,
        };
        child.voice = match rng.below(5) {
            0 | 1 => a.voice,
            2 | 3 => b.voice,
            _ => rng.below(5) as u8,
        };
    }
    inherit(child, a, b, || rng.next_f64());
}

pub(crate) fn inherit(child: &mut Mob, a: &Mob, b: &Mob, mut draw: impl FnMut() -> f64) {
    let mut bases = Bases::EMPTY;
    for (name, field, min, max) in [
        ("minecraft:max_health", &mut bases.health, 15., 30.),
        ("minecraft:jump_strength", &mut bases.jump, 0.4, 1.),
        ("minecraft:movement_speed", &mut bases.speed, 0.1125, 0.3375),
    ] {
        let value = |m: &Mob| {
            match name {
                "minecraft:max_health" => f64::from(m.max_health()),
                "minecraft:movement_speed" => m.attribute(name, m.ty.speed),
                _ => m.attribute(name, m.ty.hooks.mount.unwrap().jump()),
            }
            .clamp(min, max)
        };
        let (x, y) = (value(a), value(b));
        let spread = (x - y).abs() + (max - min) * 0.3;
        let roll = (draw() + draw() + draw()) / 3. - 0.5;
        let v = (x + y) * 0.5 + spread * roll;
        *field = if v < min {
            2. * min - v
        } else if v > max {
            2. * max - v
        } else {
            v
        };
    }
    child.data = Some(Box::new(bases));
    child.health = child.max_health();
}

const fn riding(height: fn(&Mob) -> f64) -> Riding {
    riding_with_sound(height, "minecraft:entity.horse.saddle")
}

const fn riding_with_sound(height: fn(&Mob) -> f64, sound: &'static str) -> Riding {
    Riding {
        height,
        saddle: Some(Saddle {
            distance_stat: glowberry_data::custom_stat::HORSE_ONE_CM,
            sound,
            steering: Steering::Jump,
            exit: Exit::Side,
        }),
        leash: Some(crate::entity::riding::Leash::BY_FOUR),
        ..Riding::ANIMAL
    }
}
pub(super) const fn camel_riding(sound: &'static str) -> Riding {
    Riding {
        back: |_| -0.5,
        rear_seat: Some(1.2),
        ..riding_with_sound(|mob| if sitting(mob) { 0.57 } else { 2. }, sound)
    }
}
pub(super) const UNDEAD_FOAL: [f64; 3] = [0.97753906, 1.12, 1.064];

const fn hooks(kind: Kind) -> MobHooks {
    MobHooks {
        land_stroll: if kind.camel() {
            LandStroll::Roam
        } else {
            LandStroll::Climb
        },
        comfort: Some(Comfort::Home(glowberry_data::block::GRASS_BLOCK)),
        alert: kind.camel(),
        summoned: if kind.camel() {
            Some(|mob, _, _, literal| {
                // Explicit data skips the fresh camel's initial standing delay.
                if literal {
                    start_pose(mob, 0);
                }
            })
        } else {
            None
        },
        stung: if kind.camel() {
            Some(crate::game::Game::camel_stung)
        } else {
            None
        },
        route_range: match kind {
            Llama | Trader => 40.,
            _ => MobHooks::DEFAULT.route_range,
        },
        cluster_limit: 6,
        mount: Some(kind),
        item_components: match kind {
            Horse => &[MobComponent(
                "minecraft:horse/variant",
                "Variant",
                |mob| i32::from(mob.variant),
                |mob, value| mob.variant = value.clamp(0, 6) as u8,
            )],
            Llama | Trader => &[MobComponent(
                "minecraft:llama/variant",
                "Variant",
                |mob| i32::from(mob.variant),
                |mob, value| mob.variant = value.clamp(0, 3) as u8,
            )],
            _ => &[],
        },
        baby_dimensions: match kind {
            Mule => Some([0.6982422, 0.8, 0.76]),
            Zombie => Some(UNDEAD_FOAL),
            _ => None,
        },
        metadata: Some(metadata),
        read_field: Some(read),
        write_fields: Some(write),
        heavy_landing: match kind {
            Llama | Trader => None,
            _ => Some(LANDING),
        },
        ..MobHooks::DEFAULT
    }
}
/// Heard from a drop of more than a block, hurt or not.
pub(super) const LANDING: (f64, &str, f32) = (1., "minecraft:entity.horse.land", 0.4);
/// A mount says nothing of its own when a fall hurts it.
pub(super) const NOISES: Noises = Noises {
    small_fall: "",
    big_fall: "",
    ..Noises::NEUTRAL
};
const fn breed(width: f64, height: f64) -> Option<Breeding> {
    Some(Breeding {
        baby_width: width * 0.5,
        baby_height: height * 0.5,
        baby_eye_height: height * 0.475,
        follow_speed: 1.,
        offspring,
        eating_sound: None,
    })
}
/// Hooves ring on wood, unless there is snow in the way.
fn clop(mob: &Mob, under: Option<Underfoot>) -> Option<(&'static str, f32)> {
    use glowberry_data::block;
    let under = under?;
    let ring = under.floor.block().data().sound_group().step_sound;
    let wood = [
        "minecraft:block.wood.step",
        "minecraft:block.cherry_wood.step",
        "minecraft:block.bamboo_wood.step",
        "minecraft:block.nether_wood.step",
        "minecraft:block.stem.step",
    ];
    let name = if under.feet.block() != block::SNOW.block()
        && ring.is_some_and(|sound| wood.contains(&sound.name()))
    {
        "minecraft:entity.horse.step_wood"
    } else if mob.age < 0 {
        "minecraft:entity.baby_horse.step"
    } else {
        "minecraft:entity.horse.step"
    };
    Some((name, 0.15))
}

/// A ridden horse breaks into a gallop after five steps and is then heard on
/// every third, for as long as its rider urges it on. Its last state byte
/// counts them, going round from 6 to 8.
/// Water slows all but a skeleton horse to a plain step.
const HOOVES: Footstep = Footstep::Varied(|mob, load, under| {
    if mob.nav_state.wet() {
        clop(mob, under)
    } else {
        gallop(mob, load, under)
    }
});
pub(super) const BONY_HOOVES: Footstep = Footstep::Varied(gallop);

fn gallop(mob: &mut Mob, load: Load, under: Option<Underfoot>) -> Option<(&'static str, f32)> {
    if load == Load::Nothing {
        return clop(mob, under);
    }
    let count = &mut mob.state[4];
    if load == Load::Idler {
        *count = 0;
    }
    *count = if *count == 8 { 6 } else { *count + 1 };
    match *count {
        ..=5 => Some(("minecraft:entity.horse.step_wood", 0.15)),
        6 => Some(("minecraft:entity.horse.gallop", 0.15)),
        _ => None,
    }
}

/// A turn without the rider urging it on starts the count to a gallop again.
pub fn break_stride(mob: &mut Mob) {
    mob.state[4] = 0;
}

/// Those that never gallop sound the same on every floor under a rider.
const PLOD: Footstep = Footstep::Varied(|mob, load, under| match load {
    Load::Nothing => clop(mob, under),
    _ => Some(("minecraft:entity.horse.step", 0.15)),
});

/// A camel's feet are softer on sand.
macro_rules! pads {
    ($hard:literal, $sand:literal, $volume:literal $(,)?) => {
        Footstep::Varied(|_, _, under| {
            let floor = under?.floor.block().0;
            let sandy = tags::block::CAMEL_SAND_STEP_SOUND_BLOCKS.contains(floor);
            Some((if sandy { $sand } else { $hard }, $volume))
        })
    };
}
pub(super) use pads;

// Byte 1 counts completed turns of a rear. Byte 3 remembers the seat
// when a second hit interrupts the four settling turns.
const STARTING: u8 = 25;

pub fn rearing(mob: &Mob) -> bool {
    matches!(mob.state[1], STARTING | 1..=19)
}

pub fn rear(mob: &mut Mob) {
    if mob.state[1] != STARTING {
        mob.state[3] = mob.state[1];
        mob.state[1] = STARTING;
        mob.sync.dirty = true;
    }
}

pub fn advance_rear(mob: &mut Mob) {
    mob.state[1] = match mob.state[1] {
        STARTING => 1,
        t @ 1..=23 => t + 1,
        _ => 0,
    };
    if mob.state[1] == 20 {
        mob.sync.dirty = true;
    }
}

/// The seat trails the flag by one tick, even when rising again.
fn lift(mob: &Mob) -> f64 {
    let turn = mob.state[1];
    let previous = mob.state[3];
    if turn == STARTING {
        return height(previous);
    }
    if previous != 0 && (1..=5).contains(&turn) {
        let mut lift = height(previous + 1);
        for _ in 1..turn {
            lift = (lift * 0.6 + 0.45).min(1.);
        }
        return lift;
    }
    height(turn)
}

fn height(turn: u8) -> f64 {
    match turn {
        2 => 0.45,
        3 => 0.72,
        4 => 0.882,
        5 => 0.9792,
        6..=20 => 1.,
        21 => 0.83,
        22 => 0.55645776,
        23 => 0.25528926,
        24 => 0.06010188,
        _ => 0.,
    }
}

const HORSE: MobType = MobType {
    translation: "entity.minecraft.horse",
    navigation: &navigation::FARM_GROUND,
    max_health: 53.,
    speed: 0.225_f32 as f64,
    riding: &Riding {
        back: |mob| 0.7 * lift(mob),
        ..riding(|mob| f64::from(1.44375_f32) + 0.15 * lift(mob))
    },
    food: Some(tags::item::HORSE_FOOD),
    natural_spawn: COW.natural_spawn,
    breeding: breed(1.3964844, 1.6),
    sounds: &MobSounds {
        footstep: HOOVES,
        noises: |_| &NOISES,
        ..sounds!("horse", OWN)
    },
    hooks: MobHooks {
        on_hurt: Some(|mob, rng| {
            if mob.on_ground && rng.below(3) == 0 {
                rear(mob);
            }
        }),
        after_move: Some(crate::game::Game::advance_rear),
        ..hooks(Horse)
    },
    ..storm::SKELETON_HORSE
};
const DONKEY: MobType = MobType {
    translation: "entity.minecraft.donkey",
    width: 1.3964844,
    height: 1.5,
    eye_height: 1.425,
    speed: 0.175_f32 as f64,
    riding: &riding(|_| 1.1125),
    breeding: breed(1.3964844, 1.5),
    sounds: &MobSounds {
        footstep: PLOD,
        noises: |_| &NOISES,
        ..sounds!("donkey", OWN)
    },
    hooks: hooks(Donkey),
    ..HORSE
};
const LLAMA: MobType = MobType {
    translation: "entity.minecraft.llama",
    width: 0.9_f32 as f64,
    height: 1.87_f32 as f64,
    eye_height: 1.7765,
    riding: &Riding {
        height: |_| 1.37,
        back: |_| 0.3,
        ..Riding::ANIMAL
    },
    food: Some(tags::item::LLAMA_FOOD),
    breeding: breed(0.9, 1.87),
    sounds: &MobSounds {
        noises: |_| &NOISES,
        ..sounds!("llama")
    },
    hooks: hooks(Llama),
    initial_state: [0, 1, 0, 0, 0],
    ..DONKEY
};
pub const WANDERER: &str = "minecraft:wandering_trader";

use crate::entity::mob::villager::Villager;
static WANDERING_TRADER: MobType = MobType {
    speed: 0.7,
    translation: "entity.minecraft.wandering_trader",
    sounds: &sounds!("wandering_trader", BLOCK),
    hooks: MobHooks {
        land_stroll: LandStroll::Climb,
        experience: Some(|_, _| 0),
        pockets: 8,
        read_field: Some(|mob, key, value| {
            if key != "Offers" {
                return false;
            }
            let mut v = Villager::new();
            if !v.read(key, value) {
                return false;
            }
            mob.data = Some(Box::new(v));
            true
        }),
        write_fields: Some(|mob, n| {
            if let Some(v) = mob.data::<Villager>() {
                v.write_offers(n);
            }
        }),
        tick: Some(|mob, _| {
            if mob.data::<Villager>().is_some_and(|v| v.customer.is_some()) {
                return None;
            }
            if let Some(nbt) = mob.extra.as_mut()
                && let Some(delay) = nbt.int("DespawnDelay").filter(|d| *d > 0)
            {
                Arc::make_mut(nbt).insert("DespawnDelay", delay - 1);
                if delay == 1 {
                    mob.death_ticks = 20;
                }
            }
            None
        }),
        ..MobHooks::DEFAULT
    },
    ..super::villager::VILLAGER
};

pub(super) fn register(registry: &mut MobRegistry) {
    registry.register(WANDERER, &WANDERING_TRADER);
    registry.register("minecraft:horse", &HORSE);
    registry.register("minecraft:donkey", &DONKEY);
    static MULE: MobType = MobType {
        translation: "entity.minecraft.mule",
        riding: &riding(|_| 1.2125),
        breeding: None,
        sounds: &MobSounds {
            footstep: PLOD,
            noises: |_| &NOISES,
            ..sounds!("mule", OWN)
        },
        hooks: MobHooks {
            sterile_feeding: Some(|_| "minecraft:entity.mule.eat"),
            ..hooks(Mule)
        },
        ..DONKEY
    };
    registry.register("minecraft:mule", &MULE);
    static ZOMBIE_HORSE: MobType = MobType {
        translation: "entity.minecraft.zombie_horse",
        max_health: 25.,
        riding: &Riding {
            follows_rider: true,
            jockey: Some(Jockey::ZombieHorse),
            ..riding(|_| 1.31875)
        },
        natural_spawn: Some(NaturalSpawn::MONSTER),
        food: Some(tags::item::ZOMBIE_HORSE_FOOD),
        breeding: None,
        sounds: &MobSounds {
            footstep: HOOVES,
            noises: |_| &NOISES,
            ..sounds!("zombie_horse", OWN)
        },
        hooks: MobHooks {
            sunshade: Some("body"),
            ..hooks(Zombie)
        },
        ..HORSE
    };
    registry.register("minecraft:zombie_horse", &ZOMBIE_HORSE);
    registry.register("minecraft:llama", &LLAMA);
    static TRADER_LLAMA: MobType = MobType {
        translation: "entity.minecraft.trader_llama",
        hooks: hooks(Trader),
        ..LLAMA
    };
    registry.register("minecraft:trader_llama", &TRADER_LLAMA);
    static CAMEL: MobType = MobType {
        translation: "entity.minecraft.camel",
        max_health: 32.,
        width: 1.7_f32 as f64,
        height: 2.375,
        eye_height: 2.275_f32 as f64,
        speed: 0.09_f32 as f64,
        riding: &camel_riding("minecraft:entity.camel.saddle"),
        natural_spawn: Some(NaturalSpawn::Animal {
            ground_tag: tags::block::CAMELS_SPAWNABLE_ON,
        }),
        food: Some(tags::item::CAMEL_FOOD),
        breeding: breed(1.7, 2.375),
        sounds: &MobSounds {
            footstep: pads!(
                "minecraft:entity.camel.step",
                "minecraft:entity.camel.step_sand",
                1.,
            ),
            noises: |_| &NOISES,
            ..sounds!("camel", OWN)
        },
        hooks: hooks(Camel),
        ..HORSE
    };
    registry.register("minecraft:camel", &CAMEL);
}

/// The menu's first two slots are equipment. Only the remaining slots use
/// the zero-based Items list. Decode into scratch space for one menu operation.
pub struct Menu {
    pub id: i32,
    pub wearer: EntityTypeId,
    pub columns: u8,
    slots: [ItemStack; 17],
    dirty: u8,
}
impl Menu {
    pub fn read(mob: &Mob) -> Self {
        let mut menu = Self {
            id: mob.id,
            wearer: mob.type_id,
            columns: columns(mob),
            slots: [const { ItemStack::EMPTY }; 17],
            dirty: 0,
        };
        menu.slots[0] = mob.equipment("saddle");
        menu.slots[1] = mob.equipment("body");
        if menu.columns > 0 {
            let len = menu.slot_count();
            crate::block_entity::load_items(
                mob.extra.as_ref().and_then(|n| n.get("Items")).cloned(),
                &mut menu.slots[2..len],
            );
        }
        menu
    }
    pub fn pack_slots(&self) -> &[ItemStack] {
        &self.slots[2..self.slot_count()]
    }
    pub fn slot_count(&self) -> usize {
        2 + 3 * usize::from(self.columns)
    }
    pub fn accepts(&self, slot: usize, stack: &ItemStack) -> bool {
        use glowberry_data::EquipmentSlot;
        if slot >= 2 {
            return true;
        }
        let expected = if slot == 0 {
            EquipmentSlot::Saddle
        } else {
            EquipmentSlot::Body
        };
        crate::inventory::equipment_slot(stack) == Some(expected)
            && crate::inventory::equipment::wearable(stack, self.wearer).is_some()
    }
    /// Returns whether the equipment visible to other players changed.
    pub fn write(self, mob: &mut Mob) -> bool {
        for (i, name) in ["saddle", "body"].into_iter().enumerate() {
            if self.dirty & (1 << i) == 0 {
                continue;
            }
            if self.slots[i].is_empty() {
                mob.unequip(name);
            } else {
                mob.equip_loot(name, &self.slots[i]);
            }
        }
        if self.dirty & 4 != 0 {
            let n = Arc::make_mut(mob.extra.get_or_insert_with(Default::default));
            n.remove("Items");
            crate::block_entity::save_items(n, &self.slots[2..self.slot_count()]);
        }
        self.dirty & 3 != 0
    }
    pub fn cargo(self) -> impl Iterator<Item = ItemStack> {
        let len = self.slot_count();
        self.slots
            .into_iter()
            .take(len)
            .skip(2)
            .filter(|s| !s.is_empty())
    }
}
use glowberry_protocol::packets::block::BlockPos;
impl crate::container::BlockEntityStore for Menu {
    fn mount(&self) -> Option<&Self> {
        Some(self)
    }
    fn metadata(&self, _: BlockPos) -> Option<&Compound> {
        None
    }
    fn storage_slot(&self, _: BlockPos, index: usize) -> &ItemStack {
        &self.slots[index]
    }
    fn set_storage_slot(&mut self, _: BlockPos, index: usize, stack: ItemStack) {
        self.dirty |= 1 << index.min(2);
        self.slots[index] = stack;
    }
}
