//! Vanilla mobs use the same registration and hooks as modded types.

use super::*;
use crate::entity::riding::{Exit, Jockey, Riding, Saddle, Steering};
#[cfg(test)]
use crate::loot::farm_stack;
use glowberry_data::{TagKey, tags};

pub(super) fn register(registry: &mut MobRegistry) {
    registry.register("minecraft:pig", &PIG);
    registry.register("minecraft:cow", &COW);
    registry.register(storm::MOOSHROOM, &storm::MUSHROOM_COW);
    registry.register(storm::WITCH, &storm::WITCH_TYPE);
    registry.register(storm::HORSE, &storm::SKELETON_HORSE);
    registry.register("minecraft:sheep", &SHEEP);
    registry.register("minecraft:chicken", &CHICKEN);
    registry.register("minecraft:camel_husk", &zombie::CAMEL);
    registry.register("minecraft:zombie_nautilus", &zombie::NAUTILUS);
    registry.register("minecraft:husk", &zombie::HUSK);
    registry.register("minecraft:drowned", &zombie::DROWNED);
    registry.register("minecraft:bogged", &skeleton::BOGGED);
    registry.register("minecraft:parched", &skeleton::PARCHED);
    registry.register("minecraft:zombie", &zombie::ZOMBIE);
    registry.register(zombie::INFECTED, &zombie::ZOMBIE_VILLAGER);
    registry.register(frostbite::NAME, &frostbite::FROSTBITE);
    registry.register("minecraft:creeper", &creeper::CREEPER);
    registry.register("minecraft:skeleton", &skeleton::ORDINARY);
    registry.register("minecraft:stray", &skeleton::STRAY);
    registry.register(nether::ZOMBIFIED, &nether::ZOMBIFIED_PIGLIN);
    registry.register(nether::HOGLIN, &nether::HOGLIN_TYPE);
    registry.register(nether::ZOGLIN, &nether::ZOGLIN_TYPE);
    registry.register(nether::PIGLIN, &nether::PIGLIN_TYPE);
    registry.register(nether::BRUTE, &nether::BRUTE_TYPE);
    registry.register(crate::entity::mob::villager::NAME, &villager::VILLAGER);
    registry.register("minecraft:blaze", &blaze::BLAZE);
    registry.register(breeze::NAME, &breeze::BREEZE);
    registry.register(bat::NAME, &bat::BAT);
    registry.register(rabbit::NAME, &rabbit::RABBIT);
    registry.register(frog::NAME, &frog::FROG);
    registry.register("minecraft:dolphin", &dolphin::DOLPHIN);
    registry.register(nautilus::NAME, &nautilus::NAUTILUS);
    registry.register(turtle::NAME, &turtle::TURTLE);
    registry.register(ghast::NAME, &ghast::GHAST);
    registry.register(warden::NAME, &warden::WARDEN);
    registry.register(wither::NAME, &wither::WITHER);
    registry.register(phantom::NAME, &phantom::PHANTOM);
    registry.register(creaking::NAME, &creaking::CREAKING);
    registry.register(strider::NAME, &strider::STRIDER);
    registry.register("minecraft:magma_cube", &cube::MAGMA_CUBE);
    registry.register("minecraft:slime", &cube::SLIME);
    registry.register(sulfur::NAME, &sulfur::CUBE);
    registry.register("minecraft:silverfish", &endermite::SILVERFISH);
    registry.register(
        "minecraft:wither_skeleton",
        &wither_skeleton::WITHER_SKELETON,
    );
    registry.register(spider::SPIDER_NAME, &spider::SPIDER);
    registry.register(spider::CAVE_SPIDER_NAME, &spider::CAVE_SPIDER);
    registry.register(dragon::NAME, &dragon::DRAGON);
    registry.register(shulker::NAME, &shulker::SHULKER);
    registry.register(enderman::NAME, &enderman::ENDERMAN);
    registry.register("minecraft:endermite", &endermite::ENDERMITE);
    registry.register(copper::NAME, &copper::GOLEM);
    registry.register(bee::NAME, &bee::BEE);
    registry.register(allay::NAME, &allay::ALLAY);
    registry.register(sniffer::NAME, &sniffer::SNIFFER);
    registry.register(armadillo::NAME, &armadillo::ARMADILLO);
    registry.register(fox::NAME, &fox::FOX);
    registry.register(goat::NAME, &goat::GOAT);
    registry.register(panda::NAME, &panda::PANDA);
    registry.register(polar_bear::NAME, &polar_bear::POLAR_BEAR);
    registry.register(happy_ghast::NAME, &happy_ghast::HAPPY_GHAST);
    registry.register(mannequin::NAME, &mannequin::MANNEQUIN);
    illager::register(registry);
    aquatic::register(registry);
    guardian::register(registry);
    companions::register(registry);
    mounts::register(registry);
}

/// The sounds named after a mob. It steps with its own unless a second
/// argument picks another of the [`MobSounds`] to start from.
macro_rules! sounds {
    ($animal:literal) => {
        MobSounds {
            step: concat!("minecraft:entity.", $animal, ".step"),
            ..sounds!($animal, OWN)
        }
    };
    ($animal:literal, $base:ident) => {
        MobSounds {
            ambient: concat!("minecraft:entity.", $animal, ".ambient"),
            hurt: concat!("minecraft:entity.", $animal, ".hurt"),
            death: concat!("minecraft:entity.", $animal, ".death"),
            ..MobSounds::$base
        }
    };
}

pub(crate) mod allay;
pub(crate) mod aquatic;
pub(crate) mod armadillo;
mod attributes;
pub(crate) mod bat;
pub(crate) mod bee;
pub(crate) mod blaze;
pub(crate) mod breeze;
pub(crate) mod companions;
pub(crate) mod company;
pub(crate) mod copper;
pub(crate) mod creaking;
pub(crate) mod creeper;
pub(crate) mod cube;
pub(crate) mod dolphin;
pub(crate) mod dragon;
pub(crate) mod enderman;
mod endermite;
pub(crate) mod farm;
pub(crate) mod feud;
pub(crate) mod fox;
pub(crate) mod frog;
pub(crate) mod frostbite;
pub(crate) mod ghast;
pub(crate) mod goat;
pub(crate) mod guardian;
pub(crate) mod happy_ghast;
pub(crate) mod illager;
pub(crate) mod mannequin;
pub(crate) mod mounts;
pub(crate) mod nautilus;
pub(crate) mod nether;
pub(crate) mod panda;
pub(crate) mod phantom;
pub(crate) mod polar_bear;
pub(crate) mod rabbit;
pub(crate) mod shulker;
mod skeleton;
pub(crate) mod sniffer;
pub(crate) mod spider;
pub(crate) mod storm;
pub(crate) mod strider;
pub(crate) mod sulfur;
pub(crate) mod turtle;
mod villager;
pub(crate) mod warden;
pub(crate) mod wither;
pub(crate) mod wither_skeleton;
pub(crate) mod zombie;

const TEMPT_RANGE: (Attribute, f64) = (Attribute::TemptRange, 10.);

const UNDEAD_RIDER: Riding = Riding {
    rider_offset: |mob| if mob.age < 0 { 0.1875 } else { 0.7 },
    jockey: Some(Jockey::BabyZombie),
    ..Riding::DEFAULT
};

const SKELETON_RIDER: Riding = Riding {
    rider_offset: |_| 0.7,
    ..Riding::DEFAULT
};

/// Vexes and allays hover just above their seat.
const SPRITE_RIDER: Riding = Riding {
    rider_offset: |_| -0.04_f32 as f64,
    ..Riding::DEFAULT
};

// The path probe removes all goals, including the one that paddles.
#[cfg(test)]
pub(super) static PATH_PIG: MobType = MobType {
    hooks: MobHooks {
        stroke: Some(|_, _| false),
        ..PIG.hooks
    },
    ..PIG
};

/// A pig or strider keeps the elapsed time even after the boost ends.
/// The first state byte belongs to the strider's temperature. Normal
/// boosts last at most 980 ticks, leaving room for both counters.
#[derive(Clone, Copy)]
pub(crate) struct Boost {
    pub elapsed: i32,
    pub total: Option<i32>,
}

impl Boost {
    pub fn get(mob: &Mob) -> Self {
        if let Some(boost) = mob.data::<Self>() {
            return *boost;
        }
        let [_, a, b, c, d] = mob.state;
        let total = u16::from_ne_bytes([c, d]);
        Self {
            elapsed: i32::from(u16::from_ne_bytes([a, b])),
            total: (total != 0).then_some(i32::from(total)),
        }
    }

    pub fn set(self, mob: &mut Mob) {
        if let (Ok(elapsed), Ok(total)) = (
            u16::try_from(self.elapsed),
            u16::try_from(self.total.unwrap_or(0)),
        ) && self.total != Some(0)
        {
            mob.state[1..3].copy_from_slice(&elapsed.to_ne_bytes());
            mob.state[3..].copy_from_slice(&total.to_ne_bytes());
            if mob.data::<Self>().is_some() {
                mob.data = None;
            }
        } else if let Some(large) = mob.data_mut::<Self>() {
            *large = self;
        } else {
            // Commands and foreign saves can supply arbitrary signed ints.
            mob.data = Some(Box::new(self));
        }
    }
}

fn read_boost(mob: &mut Mob, key: &str, value: &Tag) -> bool {
    if key != "item_based_steering" {
        return false;
    }
    if let Some(data) = value.as_compound() {
        Boost {
            elapsed: data.int("boost_time").unwrap_or_default(),
            total: data
                .bool("boosting")
                .unwrap_or(false)
                .then(|| data.int("boost_time_total").unwrap_or_default()),
        }
        .set(mob);
    }
    true
}

fn write_boost(mob: &Mob, nbt: &mut Compound) {
    let boost = Boost::get(mob);
    nbt.insert(
        "item_based_steering",
        Compound::new()
            .with("boosting", boost.total.is_some())
            .with("boost_time", boost.elapsed)
            .with("boost_time_total", boost.total.unwrap_or_default()),
    );
}

const PIG: MobType = MobType {
    attributes: &[TEMPT_RANGE],
    riding: &Riding {
        height: |_| 0.86875,
        saddle: Some(Saddle {
            distance_stat: glowberry_data::custom_stat::PIG_ONE_CM,
            sound: "minecraft:entity.pig.saddle",
            steering: Steering::Stick {
                item: "minecraft:carrot_on_a_stick",
                wear: 7,
                scale: |_| 0.225,
            },
            exit: Exit::Around,
        }),
        ..Riding::ANIMAL
    },
    translation: "entity.minecraft.pig",
    max_health: 10.0,
    // The float width matters when a splash duration lands on half a tick.
    width: 0.9_f32 as f64,
    height: 0.9,
    eye_height: 0.765,
    speed: 0.25,
    navigation: &navigation::FARM_GROUND,
    follow_range: 16.0,
    panic_speed: 1.25,
    tempt_speed: 1.2,
    hostile: None,
    natural_spawn: Some(NaturalSpawn::Animal {
        ground_tag: tags::block::ANIMALS_SPAWNABLE_ON,
    }),
    breeding: Some(Breeding {
        baby_width: 0.45_f32 as f64,
        baby_height: 0.45_f32 as f64,
        baby_eye_height: 0.40625,
        follow_speed: 1.1,
        offspring: inherit_appearance,
        eating_sound: Some(pig_eating_sound),
    }),
    food: Some(tags::item::PIG_FOOD),
    tempt_item: Some("minecraft:carrot_on_a_stick"),
    tracking_range: 160.0,
    descent_scale: None,
    appearance: Some(Variant {
        component: "minecraft:pig/variant",
        registry: "minecraft:pig_variant",
        default: "minecraft:temperate",
    }),
    voice: Some(Variant {
        component: "minecraft:pig/sound_variant",
        registry: "minecraft:pig_sound_variant",
        default: "minecraft:classic",
    }),
    initial_state: [0; 5],
    sounds: &sounds!("pig"),
    hooks: MobHooks {
        land_stroll: LandStroll::Climb,
        initial_metadata: Some(|mob, values| {
            values.extend([
                (19, EntityData::PigVariant(mob.variant)),
                (20, EntityData::PigSound(mob.voice)),
            ]);
        }),
        read_field: Some(read_boost),
        write_fields: Some(write_boost),
        sound: Some(pig_sound),
        ..MobHooks::DEFAULT
    },
};

pub(crate) const COW: MobType = MobType {
    attributes: &[TEMPT_RANGE],
    riding: &Riding {
        height: |_| 1.36875,
        ..Riding::ANIMAL
    },
    translation: "entity.minecraft.cow",
    max_health: 10.0,
    width: 0.9,
    height: 1.4,
    eye_height: 1.3,
    speed: 0.2_f32 as f64,
    navigation: &navigation::FARM_GROUND,
    follow_range: 16.0,
    panic_speed: 2.0,
    tempt_speed: 1.25,
    hostile: None,
    natural_spawn: Some(NaturalSpawn::Animal {
        ground_tag: tags::block::ANIMALS_SPAWNABLE_ON,
    }),
    breeding: Some(Breeding {
        baby_width: 0.45_f32 as f64,
        baby_height: 0.7_f32 as f64,
        baby_eye_height: 0.69_f32 as f64,
        follow_speed: 1.25,
        offspring: inherit_appearance,
        eating_sound: None,
    }),
    food: Some(tags::item::COW_FOOD),
    tempt_item: None,
    tracking_range: 160.0,
    descent_scale: None,
    appearance: Some(Variant {
        component: "minecraft:cow/variant",
        registry: "minecraft:cow_variant",
        default: "minecraft:temperate",
    }),
    voice: Some(Variant {
        component: "minecraft:cow/sound_variant",
        registry: "minecraft:cow_sound_variant",
        default: "minecraft:classic",
    }),
    initial_state: [0; 5],
    sounds: &sounds!("cow"),
    hooks: MobHooks {
        land_stroll: LandStroll::Climb,
        initial_metadata: Some(|mob, values| {
            values.extend([
                (18, EntityData::CowVariant(mob.variant)),
                (19, EntityData::CowSound(mob.voice)),
            ]);
        }),
        item_use: Some(ItemUse::Farm(farm::milk_cow)),
        sound: Some(cow_sound),
        voice_volume: 0.4,
        ..MobHooks::DEFAULT
    },
};

static SHEEP: MobType = MobType {
    attributes: &[TEMPT_RANGE],
    riding: &Riding {
        height: |_| 1.2375,
        ..Riding::ANIMAL
    },
    translation: "entity.minecraft.sheep",
    max_health: 8.0,
    width: 0.9,
    height: 1.3,
    eye_height: 1.235,
    speed: 0.23_f32 as f64,
    navigation: &navigation::FARM_GROUND,
    follow_range: 16.0,
    panic_speed: 1.25,
    tempt_speed: 1.1,
    hostile: None,
    natural_spawn: Some(NaturalSpawn::Animal {
        ground_tag: tags::block::ANIMALS_SPAWNABLE_ON,
    }),
    breeding: Some(Breeding {
        baby_width: 0.45_f32 as f64,
        baby_height: 0.65_f32 as f64,
        baby_eye_height: 0.65625,
        follow_speed: 1.1,
        offspring: inherit_wool,
        eating_sound: None,
    }),
    food: Some(tags::item::SHEEP_FOOD),
    tempt_item: None,
    tracking_range: 160.0,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &sounds!("sheep"),
    hooks: MobHooks {
        land_stroll: LandStroll::Climb,
        metadata: Some(|mob, values| {
            use glowberry_protocol::packets::play::SHEEP_WOOL;
            values.push((SHEEP_WOOL, EntityData::Byte(mob.state[0])));
        }),
        item_components: &[MobComponent(
            "minecraft:sheep/color",
            "Color",
            |mob| i32::from(mob.state[0] & COLOUR),
            |mob, value| mob.state[0] = (mob.state[0] & SHEARED) | (value as u8 & COLOUR),
        )],
        read_field: Some(read_sheep),
        write_fields: Some(write_sheep),
        shearing_table: Some("minecraft:shearing/sheep"),
        interact: Some(shear),
        item_use: Some(ItemUse::Farm(farm::dye)),
        grazes: true,
        generated: Some(generated_sheep),
        ..MobHooks::DEFAULT
    },
};

static CHICKEN: MobType = MobType {
    attributes: &[TEMPT_RANGE],
    riding: &Riding {
        height: |_| 0.7,
        back: |_| 0.1,
        follows_rider: true,
        despawn_when_far: Some(|mob| mob.state[4] != 0),
        ..Riding::ANIMAL
    },
    translation: "entity.minecraft.chicken",
    max_health: 4.0,
    width: 0.4,
    height: 0.7,
    eye_height: 0.644,
    speed: 0.25,
    navigation: &navigation::Ground {
        costs: navigation::Costs::TIMID.with(&[navigation::Surface::Water], 0),
        ..navigation::FARM_GROUND
    },
    follow_range: 16.0,
    panic_speed: 1.4,
    tempt_speed: 1.0,
    hostile: None,
    natural_spawn: Some(NaturalSpawn::Animal {
        ground_tag: tags::block::ANIMALS_SPAWNABLE_ON,
    }),
    breeding: Some(Breeding {
        baby_width: 0.3_f32 as f64,
        baby_height: 0.4_f32 as f64,
        baby_eye_height: 0.28125,
        follow_speed: 1.1,
        offspring: new_chick,
        eating_sound: None,
    }),
    food: Some(tags::item::CHICKEN_FOOD),
    tempt_item: None,
    tracking_range: 160.0,
    descent_scale: Some(0.6),
    appearance: Some(Variant {
        component: "minecraft:chicken/variant",
        registry: "minecraft:chicken_variant",
        default: "minecraft:temperate",
    }),
    voice: Some(Variant {
        component: "minecraft:chicken/sound_variant",
        registry: "minecraft:chicken_sound_variant",
        default: "minecraft:classic",
    }),
    initial_state: {
        let [a, b, c, d] = 6000_i32.to_ne_bytes();
        [a, b, c, d, 0]
    },
    sounds: &sounds!("chicken"),
    hooks: MobHooks {
        land_stroll: LandStroll::Climb,
        initial_metadata: Some(|mob, values| {
            values.extend([
                (18, EntityData::ChickenVariant(mob.variant)),
                (19, EntityData::ChickenSound(mob.voice)),
            ]);
        }),
        wingbeat: Some(Wingbeat::Strides(None)),
        read_field: Some(read_chicken),
        write_fields: Some(write_chicken),
        summoned: Some(summoned_chicken),
        generated: Some(|mob, _, _, random| set_egg_timer(mob, 6000 + random.below(6000))),
        tick: Some(lay_egg),
        sound: Some(chicken_sound),
        ..MobHooks::DEFAULT
    },
};

fn pig_sound(mob: &Mob, sound: MobSound) -> &'static str {
    let sounds = if mob.age < 0 {
        &sounds!("baby_pig")
    } else if matches!(sound, MobSound::Step) {
        mob.ty.sounds
    } else {
        match mob.ty.variant_name(mob.voice, true) {
            Some("minecraft:big") => &sounds!("pig_big"),
            Some("minecraft:mini") => &sounds!("pig_mini"),
            _ => mob.ty.sounds,
        }
    };
    sounds.get(sound)
}

fn pig_eating_sound(mob: &Mob) -> &'static str {
    if mob.age < 0 {
        "minecraft:entity.baby_pig.eat"
    } else {
        match mob.ty.variant_name(mob.voice, true) {
            Some("minecraft:big") => "minecraft:entity.pig_big.eat",
            Some("minecraft:mini") => "minecraft:entity.pig_mini.eat",
            _ => "minecraft:entity.pig.eat",
        }
    }
}

fn cow_sound(mob: &Mob, sound: MobSound) -> &'static str {
    if mob.ty.variant_name(mob.voice, true) == Some("minecraft:moody") {
        sounds!("cow_moody").get(sound)
    } else {
        mob.ty.sounds.get(sound)
    }
}

fn chicken_sound(mob: &Mob, sound: MobSound) -> &'static str {
    let sounds = if mob.age < 0 {
        &sounds!("baby_chicken")
    } else if mob.ty.variant_name(mob.voice, true) == Some("minecraft:picky") {
        &sounds!("chicken_picky")
    } else {
        mob.ty.sounds
    };
    sounds.get(sound)
}

const SHEARED: u8 = 16;
const COLOUR: u8 = 15;

fn inherit_appearance(child: &mut Mob, first: &Mob, second: &Mob, _: u16, rng: &mut Rng) {
    // Appearance is inherited. The sound variant keeps its registry default.
    child.variant = if rng.below(2) == 0 {
        first.variant
    } else {
        second.variant
    };
}

fn new_chick(child: &mut Mob, first: &Mob, second: &Mob, biome: u16, rng: &mut Rng) {
    inherit_appearance(child, first, second, biome, rng);
    set_egg_timer(child, 6000 + rng.below(6000) as i32);
}

fn inherit_wool(child: &mut Mob, first: &Mob, second: &Mob, _: u16, rng: &mut Rng) {
    const DYES: [&str; 16] = [
        "minecraft:white_dye",
        "minecraft:orange_dye",
        "minecraft:magenta_dye",
        "minecraft:light_blue_dye",
        "minecraft:yellow_dye",
        "minecraft:lime_dye",
        "minecraft:pink_dye",
        "minecraft:gray_dye",
        "minecraft:light_gray_dye",
        "minecraft:cyan_dye",
        "minecraft:purple_dye",
        "minecraft:blue_dye",
        "minecraft:brown_dye",
        "minecraft:green_dye",
        "minecraft:red_dye",
        "minecraft:black_dye",
    ];
    let colours = [first.state[0] & COLOUR, second.state[0] & COLOUR];
    let ingredients = colours.map(|colour| {
        glowberry_protocol::item::ItemStack::new(
            ItemId::from_name(DYES[usize::from(colour)]).unwrap(),
            1,
            None,
        )
    });
    let mixed = crate::crafting::grid_recipe(2, 1, &ingredients)
        .and_then(|recipe| DYES.iter().position(|&dye| dye == recipe.result.name()));
    child.state[0] = mixed.map_or_else(|| colours[rng.below(2) as usize], |colour| colour as u8);
}

pub(crate) fn sheared(mob: &Mob) -> bool {
    mob.state[0] & SHEARED != 0
}

fn read_sheep(mob: &mut Mob, key: &str, value: &Tag) -> bool {
    match key {
        "Color" => {
            let colour = value.as_byte().filter(|colour| (0..16).contains(colour));
            mob.state[0] = (mob.state[0] & SHEARED) | colour.unwrap_or(0) as u8;
        }
        "Sheared" => {
            mob.state[0] = (mob.state[0] & COLOUR)
                | if value.as_bool().unwrap_or(false) {
                    SHEARED
                } else {
                    0
                };
        }
        _ => return false,
    }
    true
}

fn write_sheep(mob: &Mob, nbt: &mut Compound) {
    nbt.insert("Color", (mob.state[0] & COLOUR) as i8);
    nbt.insert("Sheared", sheared(mob));
}

fn generated_sheep(
    mob: &mut Mob,
    biome: u16,
    _: glowberry_anvil::Difficulty,
    random: &mut FeatureRandom,
) {
    sheep_colour(mob, biome, random);
}

pub(crate) fn sheep_colour(
    mob: &mut Mob,
    biome: u16,
    random: &mut glowberry_features::random::Random<impl glowberry_features::random::Bits>,
) {
    let climate = |tag: TagKey| tag.contains(biome);
    let (common, uncommon) = if climate(tags::worldgen_biome::SPAWNS_COLD_VARIANT_FARM_ANIMALS) {
        (15, [0, 7, 8, 12])
    } else if climate(tags::worldgen_biome::SPAWNS_WARM_VARIANT_FARM_ANIMALS) {
        (12, [0, 7, 8, 15])
    } else {
        (0, [15, 7, 8, 12])
    };
    mob.state[0] = match random.below(100) {
        i @ 0..=14 => uncommon[(i / 5) as usize],
        15..=17 => uncommon[3],
        _ if random.below(500) == 0 => 6,
        _ => common,
    };
}

fn shear(
    mob: &mut Mob,
    item: ItemId,
    rng: &mut dyn crate::loot::InteractionRandom,
) -> Option<MobInteraction> {
    if item.name() != "minecraft:shears" || mob.age < 0 || sheared(mob) {
        return None;
    }
    let drops = rng.shear(mob);
    mob.state[0] |= SHEARED;
    mob.sync.dirty = true;
    Some(MobInteraction {
        shearing: Some(Shearing {
            drop_height: 1.,
            convert_to: None,
        }),
        drops,
        sound: "minecraft:entity.sheep.shear",
        pitch: 1.0,
        tool_damage: 1,
        consume: false,
    })
}

fn egg_timer(mob: &Mob) -> i32 {
    i32::from_ne_bytes(*mob.state.first_chunk::<4>().unwrap())
}

fn set_egg_timer(mob: &mut Mob, ticks: i32) {
    mob.state[..4].copy_from_slice(&ticks.to_ne_bytes());
}

fn read_chicken(mob: &mut Mob, key: &str, value: &Tag) -> bool {
    match key {
        "EggLayTime" => {
            if let Some(ticks) = value.as_int() {
                set_egg_timer(mob, ticks);
            }
        }
        "IsChickenJockey" => mob.state[4] = u8::from(value.as_bool().unwrap_or(false)),
        _ => return false,
    }
    true
}

fn write_chicken(mob: &Mob, nbt: &mut Compound) {
    nbt.insert("EggLayTime", egg_timer(mob));
    nbt.insert("IsChickenJockey", mob.state[4] != 0);
}

fn summoned_chicken(mob: &mut Mob, nbt: &Compound, rng: &mut Rng, _: bool) {
    if !nbt.contains("EggLayTime") {
        set_egg_timer(mob, 6000 + rng.below(6000) as i32);
    }
}

fn lay_egg(mob: &mut Mob, rng: &mut Rng) -> Option<PendingDrop> {
    if mob.age < 0 || mob.state[4] != 0 {
        return None;
    }
    let ticks = egg_timer(mob).saturating_sub(1);
    if ticks > 0 {
        set_egg_timer(mob, ticks);
        return None;
    }
    set_egg_timer(mob, 6000 + rng.below(6000) as i32);
    Some(&MobDrop {
        table: "minecraft:gameplay/chicken_lay",
        sound: Some("minecraft:entity.chicken.egg"),
        ruled: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn red_and_white_sheep_have_a_pink_unsheared_lamb() {
        let kind = test_type("sheep");
        let mut red = Mob::new(kind, 1, [0.0; 3]);
        red.state[0] = SHEARED | 14;
        let white = Mob::new(kind, 2, [0.0; 3]);
        let mut lamb = Mob::new(kind, 3, [0.0; 3]);
        inherit_wool(&mut lamb, &red, &white, 0, &mut Rng::seeded(42));
        assert_eq!(lamb.state[0], 6);
    }
}
