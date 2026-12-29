//! Ownership and equipment stay in the saved fields. Wild animals only use
//! the existing inline flags, collar colour and variant indices.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Companion {
    Cat,
    Wolf,
    Parrot,
    Ocelot,
}

pub fn sitting(mob: &Mob) -> bool {
    mob.ty.hooks.companion().is_some() && mob.state[0] & (SIT | WAITING) != 0
}

pub const CAT: &str = "minecraft:cat";
pub const WOLF: &str = "minecraft:wolf";
pub const PARROT: &str = "minecraft:parrot";
pub const OCELOT: &str = "minecraft:ocelot";
pub const SIT: u8 = 1;
pub const TRUST: u8 = 2;
/// A missing owner makes the wolf sit without changing its saved orders.
pub(crate) const WAITING: u8 = 4;

pub(super) fn register(registry: &mut MobRegistry) {
    registry.register(CAT, &CAT_TYPE);
    registry.register(WOLF, &WOLF_TYPE);
    registry.register(PARROT, &PARROT_TYPE);
    registry.register(OCELOT, &OCELOT_TYPE);
}

pub fn owner(mob: &Mob) -> Option<Uuid> {
    saved::read_uuid(mob.extra.as_ref()?, "Owner").map(Uuid::from_u128)
}

pub fn tame(mob: &mut Mob, uuid: Uuid) {
    let extra = Arc::make_mut(mob.extra.get_or_insert_with(Default::default));
    extra.insert("Owner", saved::uuid_words(uuid.as_u128()));
    match mob.ty.hooks.companion() {
        Some(Companion::Cat) => {
            extra.insert("PersistenceRequired", true);
        }
        Some(Companion::Wolf) => {
            mob.set_attribute("minecraft:max_health", 40.);
            mob.health = mob.max_health();
        }
        _ => {}
    }
    mob.sync.dirty = true;
}

fn offspring(child: &mut Mob, first: &Mob, second: &Mob, _: u16, rng: &mut Rng) {
    let parent = if rng.below(2) == 0 { first } else { second };
    child.variant = parent.variant;
    child.state[1] = if rng.below(2) == 0 { first } else { second }.state[1];
    if child.ty.hooks.companion() == Some(Companion::Wolf)
        && let Some(voice) = &child.ty.voice
        && let Some(registry) = SyncedRegistry::get(voice.registry)
    {
        child.voice = rng.below(registry.entries.len() as u32) as u8;
    }
    if let Some(uuid) = owner(first) {
        tame(child, uuid);
    }
}

fn read(mob: &mut Mob, key: &str, value: &Tag) -> bool {
    match (mob.ty.hooks.companion().expect("companion hooks"), key) {
        (Companion::Cat | Companion::Wolf, "CollarColor") => {
            mob.state[1] = value.as_byte().unwrap_or(14) as u8 & 15
        }
        (Companion::Ocelot, "Trusting") => {
            mob.state[0] = u8::from(value.as_bool() == Some(true)) * TRUST
        }
        (Companion::Cat | Companion::Wolf | Companion::Parrot, "Sitting") => {
            mob.state[0] = u8::from(value.as_bool() == Some(true)) * SIT
        }
        (Companion::Parrot, "Variant") => {
            mob.variant = value.as_int().unwrap_or(0).clamp(0, 4) as u8
        }
        (Companion::Wolf, "anger_end_time") => return *value == Tag::Long(-1),
        _ => return false,
    }
    true
}

pub fn anger_end(mob: &Mob) -> i64 {
    mob.extra
        .as_ref()
        .and_then(|n| n.long("anger_end_time"))
        .unwrap_or(-1)
}

fn write(mob: &Mob, nbt: &mut Compound) {
    let kind = mob.ty.hooks.companion().expect("companion hooks");
    if kind == Companion::Ocelot {
        nbt.insert("Trusting", mob.state[0] & TRUST != 0);
        return;
    }
    nbt.insert("Sitting", mob.state[0] & SIT != 0);
    if kind == Companion::Parrot {
        nbt.insert("Variant", i32::from(mob.variant));
    } else {
        nbt.insert("CollarColor", mob.state[1] as i8);
        if kind == Companion::Wolf {
            nbt.insert("anger_end_time", anger_end(mob));
        }
    }
}

fn metadata(mob: &Mob, values: &mut Metadata<'_>) {
    let kind = mob.ty.hooks.companion().expect("companion hooks");
    if kind == Companion::Ocelot {
        values.push((18, EntityData::Bool(mob.state[0] & TRUST != 0)));
        return;
    }
    let uuid = owner(mob);
    values.push((
        18,
        EntityData::Byte(u8::from(sitting(mob)) | (u8::from(uuid.is_some()) << 2)),
    ));
    values.push((19, EntityData::Owner(uuid)));
    let colour = EntityData::VarInt(i32::from(mob.state[1]));
    match kind {
        Companion::Cat => values.extend([
            (20, EntityData::CatVariant(mob.variant)),
            (23, colour),
            (24, EntityData::CatSound(mob.voice)),
        ]),
        Companion::Wolf => values.extend([
            (21, colour),
            (22, EntityData::VarLong(anger_end(mob))),
            (23, EntityData::WolfVariant(mob.variant)),
            (24, EntityData::WolfSound(mob.voice)),
        ]),
        _ => values.push((20, EntityData::VarInt(i32::from(mob.variant)))),
    }
}

const BASE: MobType = MobType {
    attributes: &[(Attribute::AttackDamage, 3.), TEMPT_RANGE],
    translation: "entity.minecraft.ocelot",
    max_health: 10.,
    width: 0.6_f32 as f64,
    height: 0.7_f32 as f64,
    eye_height: 0.595_f32 as f64,
    speed: 0.3_f32 as f64,
    navigation: &navigation::FARM_GROUND,
    follow_range: 16.,
    panic_speed: 1.25,
    tempt_speed: 0.6,
    breeding: Some(breed(0.3, 0.35, 0.2975)),
    hostile: None,
    natural_spawn: Some(NaturalSpawn::Ocelot),
    food: Some(tags::item::OCELOT_FOOD),
    tempt_item: None,
    tracking_range: 160.,
    riding: &Riding::ANIMAL,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0, 14, 0, 0, 0],
    sounds: &sounds!("ocelot", BLOCK),
    hooks: MobHooks {
        metadata: Some(metadata),
        read_field: Some(read),
        write_fields: Some(write),
        persistent: Some(|m| owner(m).is_some() || m.state[0] & TRUST != 0),
        ..MobHooks::DEFAULT
    },
};

const fn breed(baby_width: f64, baby_height: f64, baby_eye_height: f64) -> Breeding {
    Breeding {
        baby_width,
        baby_height,
        baby_eye_height,
        follow_speed: 1.1,
        offspring,
        eating_sound: None,
    }
}

static OCELOT_TYPE: MobType = MobType {
    riding: &Riding {
        despawn_when_far: Some(|m| m.ticks > 2400 && m.state[0] & TRUST == 0),
        ..Riding::ANIMAL
    },
    hooks: MobHooks {
        land_stroll: LandStroll::Climb,
        item_use: Some(ItemUse::Companion(Companion::Ocelot)),
        comfort: Some(Comfort::Canopy),
        prey: Some(|prey, world| {
            prey.type_id.name() == "minecraft:chicken" || turtle::is_easy_prey(prey, world)
        }),
        ..BASE.hooks
    },
    ..BASE
};
static CAT_TYPE: MobType = MobType {
    translation: "entity.minecraft.cat",
    eye_height: 0.35,
    natural_spawn: Some(NaturalSpawn::Animal {
        ground_tag: tags::block::ANIMALS_SPAWNABLE_ON,
    }),
    food: Some(tags::item::CAT_FOOD),
    breeding: Some(breed(0.3, 0.35, 0.175)),
    appearance: Some(Variant {
        component: "minecraft:cat/variant",
        registry: "minecraft:cat_variant",
        default: "minecraft:black",
    }),
    voice: Some(Variant {
        component: "minecraft:cat/sound_variant",
        registry: "minecraft:cat_sound_variant",
        default: "minecraft:classic",
    }),
    sounds: &sounds!("cat", BLOCK),
    hooks: MobHooks {
        land_stroll: LandStroll::Climb,
        item_components: &[MobComponent(
            "minecraft:cat/collar",
            "CollarColor",
            |mob| i32::from(mob.state[1]),
            |mob, value| mob.state[1] = value as u8 & 15,
        )],
        item_use: Some(ItemUse::Companion(Companion::Cat)),
        prey: Some(|prey, world| {
            prey.type_id.name() == rabbit::NAME || turtle::is_easy_prey(prey, world)
        }),
        loot_table: Some("minecraft:entities/cat"),
        // The only biome-independent natural cat entry is the hut override.
        generated: Some(|mob, _, _, _| {
            if let Some(id) = mob.ty.variant_id("minecraft:all_black", false) {
                mob.variant = id;
            }
        }),
        ..BASE.hooks
    },
    ..BASE
};
// Companions with a tame hunt have no hostile goal. Its first four
// bytes hold the prey's runtime id, separate from courtship and anger.
pub(crate) fn hunted_prey(mob: &Mob) -> i32 {
    i32::from_ne_bytes(*mob.goals.0.first_chunk().unwrap())
}

pub(crate) fn set_hunted_prey(mob: &mut Mob, id: i32) {
    mob.goals.0[..4].copy_from_slice(&id.to_ne_bytes());
}

fn skeleton_prey(prey: &Mob) -> bool {
    matches!(
        prey.type_id.name(),
        "minecraft:skeleton"
            | "minecraft:stray"
            | "minecraft:bogged"
            | "minecraft:wither_skeleton"
            | "minecraft:parched"
    )
}

/// Above the sitting flags a wolf keeps a wet coat (1), then the remaining
/// shake time in pairs of ticks. Going back in cancels a shake in progress.
pub(crate) fn shake(mob: &mut Mob, raining: bool) -> Option<u8> {
    let coat = mob.state[0] >> 3;
    let wet = mob.nav_state.wet() || raining;
    let (next, event) = if wet {
        (1, (coat > 1).then_some(56))
    } else if coat == 1 && mob.on_ground && mob.path_target().is_none() {
        (21, Some(8))
    } else if coat > 1 && mob.ticks.is_multiple_of(2) {
        (if coat == 2 { 0 } else { coat - 1 }, None)
    } else {
        return None;
    };
    mob.state[0] = (mob.state[0] & 7) | (next << 3);
    event
}

static WOLF_TYPE: MobType = MobType {
    attributes: &[(Attribute::AttackDamage, 4.), TEMPT_RANGE],
    translation: "entity.minecraft.wolf",
    navigation: &navigation::Ground {
        costs: navigation::Costs::TIMID.with(&[navigation::Surface::AbovePowder], -1),
        ..navigation::FARM_GROUND
    },
    natural_spawn: Some(NaturalSpawn::Animal {
        ground_tag: tags::block::WOLVES_SPAWNABLE_ON,
    }),
    max_health: 8.,
    height: 0.85_f32 as f64,
    eye_height: 0.68,
    food: Some(tags::item::WOLF_FOOD),
    breeding: Some(breed(0.3, 0.425, 0.34)),
    appearance: Some(Variant {
        component: "minecraft:wolf/variant",
        registry: "minecraft:wolf_variant",
        default: "minecraft:pale",
    }),
    voice: Some(Variant {
        component: "minecraft:wolf/sound_variant",
        registry: "minecraft:wolf_sound_variant",
        default: "minecraft:classic",
    }),
    sounds: &sounds!("wolf"),
    panic_speed: 0.,
    hooks: MobHooks {
        land_stroll: LandStroll::Climb,
        voice_volume: 0.4,
        neutral: Some(NeutralAnger {
            may_anger_at: Some(|mob, uuid| owner(mob) != Some(uuid)),
            on_hit: Some(crate::game::Game::wolf_hurt_by),
            on_activate: Some(crate::game::Game::target_player_on_activate),
            alert_pack: Some(crate::game::Game::alert_wolf_pack),
            sync_metadata: true,
            ..NeutralAnger::DEFAULT
        }),
        cluster_limit: 8,
        sound: Some(|mob, action| match action {
            MobSound::Step if mob.age < 0 => "minecraft:entity.baby_wolf.step",
            _ => mob.ty.sounds.get(action),
        }),
        item_components: &[MobComponent(
            "minecraft:wolf/collar",
            "CollarColor",
            |mob| i32::from(mob.state[1]),
            |mob, value| mob.state[1] = value as u8 & 15,
        )],
        item_use: Some(ItemUse::Companion(Companion::Wolf)),
        after_move: Some(crate::game::Game::dry_wolf),
        tame_prey: Some(skeleton_prey),
        player_credit: Some(|mob| owner(mob).is_some()),
        prey: Some(|prey, world| {
            skeleton_prey(prey)
                || matches!(
                    prey.type_id.name(),
                    "minecraft:sheep" | rabbit::NAME | fox::NAME
                )
                || turtle::is_easy_prey(prey, world)
        }),
        ..BASE.hooks
    },
    ..BASE
};
static PARROT_TYPE: MobType = MobType {
    attributes: &[
        (Attribute::AttackDamage, 3.),
        TEMPT_RANGE,
        (Attribute::FlyingSpeed, 0.4_f32 as f64),
    ],
    translation: "entity.minecraft.parrot",
    max_health: 6.,
    width: 0.5,
    height: 0.9_f32 as f64,
    eye_height: 0.54,
    speed: 0.2_f32 as f64,
    breeding: None,
    food: Some(tags::item::PARROT_FOOD),
    natural_spawn: Some(NaturalSpawn::Animal {
        ground_tag: tags::block::PARROTS_SPAWNABLE_ON,
    }),
    sounds: &sounds!("parrot"),
    descent_scale: Some(0.6),
    navigation: &bee::flight::Air,
    hooks: MobHooks {
        land_stroll: LandStroll::Level,
        comfort: Some(Comfort::Home(glowberry_data::block::GRASS_BLOCK)),
        item_components: &[MobComponent(
            "minecraft:parrot/variant",
            "Variant",
            |mob| i32::from(mob.variant),
            |mob, value| mob.variant = value.clamp(0, 4) as u8,
        )],
        item_use: Some(ItemUse::Companion(Companion::Parrot)),
        treetops: true,
        no_young: true,
        loot_table: Some("minecraft:entities/parrot"),
        flight: Some(FlightGoal::Perch),
        alights: true,
        wingbeat: Some(Wingbeat::Strides(Some("minecraft:entity.parrot.fly"))),
        generated: Some(|mob, _, _, random| {
            mob.age = 0;
            mob.variant = random.below(5) as u8;
        }),
        ..BASE.hooks
    },
    ..BASE
};
