use super::*;
use hostile::{Despawn, Hostile, Melee, PlayerTargeting, Ranged};
use std::sync::OnceLock;

pub const PILLAGER: &str = "minecraft:pillager";
pub const VEX: &str = "minecraft:vex";

#[derive(Clone, Copy, PartialEq)]
pub enum Role {
    Pillager,
    Vindicator,
    Evoker,
    Ravager,
    Illusioner,
}

pub(super) fn register(registry: &mut MobRegistry) {
    registry.register("minecraft:iron_golem", &IRON_GOLEM);
    registry.register("minecraft:snow_golem", &SNOW_GOLEM);
    registry.register(PILLAGER, &ARCHER);
    registry.register("minecraft:vindicator", &VINDICATOR);
    registry.register("minecraft:evoker", &EVOKER);
    registry.register("minecraft:ravager", &RAVAGER);
    registry.register(VEX, &SPIRIT);
    registry.register("minecraft:giant", &GIANT);
    registry.register("minecraft:illusioner", &ILLUSIONER);
}

const HOSTILE: Hostile = Hostile {
    targeting: PlayerTargeting {
        search_interval: 5,
        unseen_updates: 30,
        min_range: 0.,
    },
    despawn: Despawn::MONSTER,
    melee: None,
    ranged: None,
    burns_in_daylight: false,
    baby: None,
    armour: 0.,
    experience: 5,
};

const fn melee(damage: f32, speed: f64) -> Melee {
    Melee {
        damage,
        speed,
        interval: 20,
        reach: 0.828_285_648_512_600_4,
        raise_arms_after: 0,
    }
}

// Raiders have no breeding goal. Its bytes are free alongside the hostile goal.
pub fn celebrating(mob: &Mob) -> bool {
    mob.goals.1[0] != 0
}

pub fn celebrate(mob: &mut Mob, on: bool) {
    if celebrating(mob) != on {
        mob.goals.1[0] = u8::from(on);
        mob.sync.dirty = true;
        mob.reset_navigation();
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
#[repr(u8)]
pub enum Illusion {
    #[default]
    None,
    Mirror = 4,
    Blind = 5,
}

// Only live cooldowns need storage. The bow owns the first four state bytes,
// leaving the fifth for the saved cast timer.
#[derive(Clone, Copy, Default)]
pub struct Spells {
    pub pose: Illusion,
    pub mirror: u16,
    pub blind: u8,
    pub windup: u8,
}

// The last victim outlives both cooldowns. Illusioners have neither variants
// nor courtship, so the network id can stay inline even after combat.
pub fn last_blinded(mob: &Mob) -> i32 {
    i32::from_ne_bytes([mob.variant, mob.voice, mob.goals.1[1], mob.goals.1[2]])
}

pub fn remember_blindness(mob: &mut Mob, id: i32) {
    [mob.variant, mob.voice, mob.goals.1[1], mob.goals.1[2]] = id.to_ne_bytes();
}

fn raider_metadata(mob: &Mob, values: &mut Metadata<'_>) {
    values.push((16, EntityData::Bool(celebrating(mob))));
    match mob.ty.hooks.attack {
        Some(AttackGoal::Raider(Role::Pillager)) => {
            values.push((17, EntityData::Bool(mob.state[3] != 0)))
        }
        Some(AttackGoal::Raider(Role::Evoker)) => values.push((17, EntityData::Byte(mob.state[1]))),
        Some(AttackGoal::Raider(Role::Illusioner)) => {
            let pose = mob.data::<Spells>().map_or(Illusion::None, |s| s.pose);
            values.push((17, EntityData::Byte(pose as u8)));
        }
        Some(AttackGoal::Witch) => values.push((17, EntityData::Bool(mob.state[0] != 0))),
        _ => {}
    }
}

pub(super) const RAIDER: MobHooks = MobHooks {
    monster_rules: MonsterRules::AlwaysBright,
    land_stroll: LandStroll::Level,
    metadata: Some(raider_metadata),
    persistent: Some(|mob| raid(mob).is_some()),
    spawn_gear: Some(|mob, _| equip(mob)),
    read_field: Some(|mob, key, value| {
        let index = match key {
            "AttackTick" if mob.type_id.name() == "minecraft:ravager" => 0,
            "StunTick" if mob.type_id.name() == "minecraft:ravager" => 1,
            "RoarTick" if mob.type_id.name() == "minecraft:ravager" => 2,
            "SpellTicks" if mob.ty.hooks.attack == Some(AttackGoal::Raider(Role::Evoker)) => 0,
            "SpellTicks" if mob.ty.hooks.attack == Some(AttackGoal::Raider(Role::Illusioner)) => 4,
            "CanJoinRaid" => {
                if mob.ty.hooks.attack == Some(AttackGoal::Witch) {
                    mob.state[2] = u8::from(value.as_bool() == Some(true));
                    return true;
                }
                return value.as_bool() == Some(true);
            }
            "PatrolLeader" | "Patrolling" => return value.as_bool() == Some(false),
            "Wave" => return value.as_int() == Some(0),
            _ => return false,
        };
        mob.state[index] = value.as_int().unwrap_or_default().clamp(0, 255) as u8;
        true
    }),
    write_fields: Some(|mob, nbt| {
        nbt.insert(
            "CanJoinRaid",
            mob.ty.hooks.attack != Some(AttackGoal::Witch) || mob.state[2] != 0,
        );
        nbt.insert("Wave", 0_i32);
        nbt.insert("PatrolLeader", false);
        nbt.insert("Patrolling", false);
        match mob.ty.hooks.attack {
            Some(AttackGoal::Raider(Role::Ravager)) => {
                for (key, ticks) in ["AttackTick", "StunTick", "RoarTick"]
                    .into_iter()
                    .zip(mob.state)
                {
                    nbt.insert(key, i32::from(ticks));
                }
            }
            Some(AttackGoal::Raider(Role::Evoker)) => {
                nbt.insert("SpellTicks", i32::from(mob.state[0]));
            }
            Some(AttackGoal::Raider(Role::Illusioner)) => {
                nbt.insert("SpellTicks", i32::from(mob.state[4]));
            }
            Some(AttackGoal::Raider(Role::Pillager)) => {
                nbt.insert("Inventory", Vec::<Tag>::new());
            }
            _ => {}
        }
    }),
    ..MobHooks::DEFAULT
};

const VINDICATOR: MobType = MobType {
    translation: "entity.minecraft.vindicator",
    navigation: &navigation::WILD_GROUND,
    max_health: 24.,
    height: 1.95_f32 as f64,
    eye_height: 1.6575_f32 as f64,
    speed: 0.35_f32 as f64,
    follow_range: 12.,
    riding: &Riding {
        rider_offset: |_| 0.6,
        ..Riding::DEFAULT
    },
    natural_spawn: None,
    hostile: Some(Hostile {
        melee: Some(melee(5., 1.)),
        ..HOSTILE
    }),
    sounds: &sounds!("vindicator", BLOCK),
    hooks: MobHooks {
        attack: Some(AttackGoal::Raider(Role::Vindicator)),
        stroll_speed: Some(0.6),
        melee_check_interval: 20,
        opens_doors: Some(|mob| raid(mob).is_some()),
        ..RAIDER
    },
    ..skeleton::SKELETON
};

const ARCHER: MobType = MobType {
    attributes: &[(Attribute::AttackDamage, 5.)],
    translation: "entity.minecraft.pillager",
    follow_range: 32.,
    natural_spawn: Some(NaturalSpawn::Outpost),
    hostile: Some(Hostile {
        ranged: Some(Ranged {
            range: 8.,
            ..nether::PIGLIN_HOSTILE.ranged.unwrap()
        }),
        ..HOSTILE
    }),
    sounds: &sounds!("pillager", BLOCK),
    hooks: MobHooks {
        comfort: Some(Comfort::Anywhere),
        pockets: 5,
        cluster_limit: 1,
        equipment_pickup: EquipmentPickup::By(crate::game::Game::pick_up_banner),
        preferred_weapons: Some(tags::item::PILLAGER_PREFERRED_WEAPONS),
        attack: Some(AttackGoal::Raider(Role::Pillager)),
        generated: Some(|mob, _, _, rng| {
            equip(mob);
            if rng.next_f32() < 0.06 {
                banner(mob);
            }
        }),
        ..RAIDER
    },
    ..VINDICATOR
};

const EVOKER: MobType = MobType {
    attributes: &[(Attribute::AttackDamage, 2.)],
    translation: "entity.minecraft.evoker",
    speed: 0.5,
    hostile: Some(Hostile {
        experience: 10,
        ..HOSTILE
    }),
    sounds: &sounds!("evoker", BLOCK),
    hooks: MobHooks {
        attack: Some(AttackGoal::Raider(Role::Evoker)),
        ..RAIDER
    },
    ..VINDICATOR
};

const ILLUSIONER: MobType = MobType {
    translation: "entity.minecraft.illusioner",
    max_health: 32.,
    follow_range: 18.,
    hostile: Some(Hostile {
        ranged: Some(skeleton::BOW),
        ..HOSTILE
    }),
    sounds: &sounds!("illusioner", BLOCK),
    hooks: MobHooks {
        attack: Some(AttackGoal::Raider(Role::Illusioner)),
        edited: Some(|mob, before| mob.data = before),
        ..RAIDER
    },
    ..EVOKER
};

// The base changes before target selection, including with AI disabled.
pub(crate) fn ravager_speed(mob: &mut Mob) -> Option<MobAction> {
    let [attack, stun, roar, ..] = mob.state;
    let goal = if mob.goal_target == 0 {
        mob.ty.speed
    } else {
        0.35
    };
    if mob.extra.is_none() && goal == mob.ty.speed && attack | stun | roar == 0 {
        return None;
    }
    let name = "minecraft:movement_speed";
    let current = mob.saved_attribute(name, mob.ty.speed).0;
    let next = if attack | stun | roar != 0 {
        0.
    } else {
        current + (goal - current) * 0.1
    };
    if next != current {
        mob.set_attribute(name, next);
        mob.state[SPEED_CHANGED] = 1;
    }
    None
}

const SPEED_CHANGED: usize = 3;

const RAVAGER: MobType = MobType {
    attributes: &[
        (Attribute::AttackKnockback, 1.5),
        (Attribute::StepHeight, 1.),
    ],
    translation: "entity.minecraft.ravager",
    navigation: &navigation::Ground {
        costs: navigation::Costs::USUAL.with(&[navigation::Surface::Leaves], 0),
        ..navigation::WILD_GROUND
    },
    max_health: 100.,
    follow_range: 32.,
    width: 1.95_f32 as f64,
    height: 2.2_f32 as f64,
    eye_height: (2.2_f32 * 0.85) as f64,
    speed: 0.3,
    tracking_range: 160.,
    riding: &Riding {
        height: |_| 2.2625,
        ..Riding::DEFAULT
    },
    hostile: Some(Hostile {
        melee: Some(melee(12., 1.)),
        experience: 20,
        ..HOSTILE
    }),
    initial_state: [0; 5],
    sounds: &sounds!("ravager"),
    hooks: MobHooks {
        land_stroll: LandStroll::Climb,
        melee_check_interval: 20,
        attack: Some(AttackGoal::Raider(Role::Ravager)),
        elbows_in: true,
        knockback_resistance: 0.75,
        before_tick: Some(ravager_speed),
        on_horizontal_collision: Some(crate::game::Game::ravager_collision),
        speed_change_flag: Some(SPEED_CHANGED),
        ..RAIDER
    },
    ..VINDICATOR
};

// A live target for raiders. Village summoning and defence are separate goals.
const IRON_GOLEM: MobType = MobType {
    attributes: &[(Attribute::AttackDamage, 15.), (Attribute::StepHeight, 1.)],
    translation: "entity.minecraft.iron_golem",
    initial_state: [0; 5],
    max_health: 100.,
    width: 1.4_f32 as f64,
    height: 2.7_f32 as f64,
    eye_height: 2.295_f32 as f64,
    speed: 0.25,
    follow_range: 16.,
    tracking_range: 160.,
    riding: &Riding {
        leash: Riding::ANIMAL.leash,
        ..Riding::DEFAULT
    },
    hostile: None,
    sounds: &MobSounds {
        ambient: "",
        hurt: "minecraft:entity.iron_golem.hurt",
        death: "minecraft:entity.iron_golem.death",
        step: "minecraft:entity.iron_golem.step",
        footstep: Footstep::Own(1.),
        ..MobSounds::OWN
    },
    hooks: MobHooks {
        land_stroll: LandStroll::Roam,
        stroll_interval: 120,
        comfort: Some(Comfort::Footing),
        experience: Some(|_, _| 0),
        neutral: Some(NeutralAnger {
            can_anger: Some(|mob| mob.state[0] == 0),
            on_activate: Some(crate::game::Game::target_player_on_activate),
            peaceful_passive: false,
            ..NeutralAnger::DEFAULT
        }),
        knockback_resistance: 1.,
        holds_breath: Some(|_| true),
        read_field: Some(|mob, key, value| {
            if key != "PlayerCreated" {
                return false;
            }
            mob.state[0] = u8::from(value.as_byte() == Some(1));
            true
        }),
        write_fields: Some(|mob, n| {
            n.insert("PlayerCreated", mob.state[0] != 0);
        }),
        metadata: Some(|mob, v| v.push((16, EntityData::Byte(mob.state[0])))),
        ..GIANT.hooks
    },
    ..GIANT
};

const GIANT: MobType = MobType {
    attributes: &[
        (Attribute::AttackDamage, 50.),
        (Attribute::CameraDistance, 16.),
    ],
    translation: "entity.minecraft.giant",
    max_health: 100.,
    speed: 0.5,
    width: 3.6_f32 as f64,
    height: 12.,
    eye_height: 10.44_f32 as f64,
    tracking_range: 160.,
    riding: &Riding::DEFAULT,
    hostile: Some(Hostile {
        targeting: PlayerTargeting {
            search_interval: 0,
            ..HOSTILE.targeting
        },
        ..HOSTILE
    }),
    natural_spawn: None,
    sounds: &MobSounds {
        ambient: "",
        hurt: "minecraft:entity.hostile.hurt",
        death: "minecraft:entity.hostile.death",
        ..MobSounds::BLOCK
    },
    hooks: MobHooks {
        land_stroll: LandStroll::Never,
        comfort: Some(Comfort::Light),
        ..MobHooks::DEFAULT
    },
    ..skeleton::SKELETON
};

const SPIRIT: MobType = MobType {
    translation: "entity.minecraft.vex",
    navigation: &navigation::WILD_GROUND,
    max_health: 14.,
    speed: 0.7,
    width: 0.4_f32 as f64,
    height: 0.8_f32 as f64,
    eye_height: 0.51875_f32 as f64,
    riding: &SPRITE_RIDER,
    hostile: Some(Hostile {
        melee: Some(melee(4., 1.)),
        ..HOSTILE
    }),
    natural_spawn: None,
    sounds: &sounds!("vex", BLOCK),
    hooks: MobHooks {
        monster_rules: MonsterRules::AlwaysBright,
        attack: Some(AttackGoal::Vex),
        flight: Some(FlightGoal::Charge),
        fire_immune: true,
        pushes: false,
        spawn_gear: Some(|mob, _| equip(mob)),
        metadata: Some(|mob, values| values.push((16, EntityData::Byte(mob.state[4])))),
        read_field: Some(|mob, key, value| {
            if key != "life_ticks" {
                return false;
            }
            mob.state[..4].copy_from_slice(&value.as_int().unwrap_or(1).max(1).to_ne_bytes());
            true
        }),
        write_fields: Some(|mob, nbt| {
            nbt.insert("NoGravity", true);
            let ticks = life(mob);
            if ticks > 0 {
                nbt.insert("life_ticks", ticks);
            }
        }),
        ..MobHooks::DEFAULT
    },
    ..skeleton::SKELETON
};

pub fn life(mob: &Mob) -> i32 {
    i32::from_ne_bytes(*mob.state.first_chunk().unwrap())
}

pub fn equip(mob: &mut Mob) {
    static CROSSBOW: OnceLock<Arc<Compound>> = OnceLock::new();
    static AXE: OnceLock<Arc<Compound>> = OnceLock::new();
    static SWORD: OnceLock<Arc<Compound>> = OnceLock::new();
    static BOW: OnceLock<Arc<Compound>> = OnceLock::new();
    match mob.type_id.name() {
        PILLAGER => nether::equip_mainhand(mob, &CROSSBOW, nether::CROSSBOW),
        "minecraft:vindicator" => nether::equip_mainhand(mob, &AXE, "minecraft:iron_axe"),
        "minecraft:illusioner" => nether::equip_mainhand(mob, &BOW, "minecraft:bow"),
        VEX => {
            nether::equip_mainhand(mob, &SWORD, "minecraft:iron_sword");
            Arc::make_mut(mob.extra.as_mut().unwrap())
                .insert("drop_chances", Compound::new().with("mainhand", 0_f32));
        }
        _ => {}
    }
}

/// The banner a captain wears, as saved.
fn ominous_banner() -> Compound {
    let layers = [
        ("cyan", "rhombus"),
        ("light_gray", "stripe_bottom"),
        ("gray", "stripe_center"),
        ("light_gray", "border"),
        ("black", "stripe_middle"),
        ("light_gray", "half_horizontal"),
        ("light_gray", "circle"),
        ("black", "border"),
    ];
    let patterns = layers
        .into_iter()
        .map(|(colour, pattern)| {
            Tag::compound(
                Compound::new()
                    .with("color", colour)
                    .with("pattern", format!("minecraft:{pattern}")),
            )
        })
        .collect::<Vec<_>>();
    let components = Compound::new()
        .with("minecraft:banner_patterns", patterns)
        .with(
            "minecraft:item_name",
            Compound::new().with("translate", "block.minecraft.ominous_banner"),
        )
        .with("minecraft:rarity", "uncommon")
        .with(
            "minecraft:tooltip_display",
            Compound::new().with(
                "hidden_components",
                vec![Tag::from("minecraft:banner_patterns")],
            ),
        );
    Compound::new()
        .with("id", "minecraft:white_banner")
        .with("count", 1_i32)
        .with("components", components)
}

pub fn is_ominous(stack: &ItemStack) -> bool {
    static BANNER: OnceLock<ItemStack> = OnceLock::new();
    stack.item().name() == "minecraft:white_banner"
        && crate::inventory::same_stack(
            stack,
            BANNER.get_or_init(|| ItemStack::from_nbt(&ominous_banner()).unwrap()),
        )
}

pub fn banner(mob: &mut Mob) {
    let extra = Arc::make_mut(mob.extra.get_or_insert_with(Default::default));
    extra.insert("PatrolLeader", true);
    for (key, value) in [
        ("equipment", Tag::compound(ominous_banner())),
        ("drop_chances", Tag::Float(2.)),
    ] {
        if extra.compound(key).is_none() {
            extra.insert(key, Compound::new());
        }
        extra.compound_mut(key).unwrap().insert("head", value);
    }
}

/// The raid a raider has joined. Vanilla's own keys hold it, so a raider
/// loads into the raid it left.
pub fn raid(mob: &Mob) -> Option<i32> {
    mob.extra.as_ref()?.int("RaidId")
}

pub fn join_raid(mob: &mut Mob, raid: i32, wave: i32) {
    let extra = Arc::make_mut(mob.extra.get_or_insert_with(Default::default));
    extra.insert("RaidId", raid);
    extra.insert("Wave", wave);
}

/// The wave it came with stays on its record.
pub fn leave_raid(mob: &mut Mob) {
    celebrate(mob, false);
    if raid(mob).is_some() {
        Arc::make_mut(mob.extra.as_mut().unwrap()).remove("RaidId");
    }
}

/// Whether it would join a raid it wandered into. Every raider would but
/// a witch, which only does if it came with a patrol or a wave.
pub fn joins_raids(mob: &Mob) -> bool {
    if mob.ty.hooks.attack == Some(AttackGoal::Witch) {
        mob.state[2] != 0
    } else {
        mob.extra
            .as_ref()
            .is_none_or(|extra| extra.bool("CanJoinRaid") != Some(false))
    }
}

/// Marks a witch as one that came with a wave.
pub fn recruit_witch(mob: &mut Mob) {
    mob.state[2] = 1;
}

pub fn is_captain(mob: &Mob) -> bool {
    mob.extra
        .as_ref()
        .is_some_and(|extra| extra.bool("PatrolLeader") == Some(true))
}

const SNOW_GOLEM: MobType = MobType {
    attributes: &[],
    translation: "entity.minecraft.snow_golem",
    max_health: 4.,
    width: 0.7_f32 as f64,
    height: 1.9_f32 as f64,
    eye_height: 1.7_f32 as f64,
    speed: 0.2_f32 as f64,
    follow_range: 16.,
    riding: &Riding {
        leash: Riding::ANIMAL.leash,
        ..Riding::DEFAULT
    },
    initial_state: [16, 0, 0, 0, 0],
    sounds: &MobSounds {
        ambient: "minecraft:entity.snow_golem.ambient",
        hurt: "minecraft:entity.snow_golem.hurt",
        death: "minecraft:entity.snow_golem.death",
        ..MobSounds::BLOCK
    },
    hooks: MobHooks {
        land_stroll: LandStroll::Climb,
        no_young: true,
        experience: Some(|_, _| 0),
        water_sensitive: true,
        after_move: Some(crate::game::Game::snow_trail),
        shearing_table: Some("minecraft:shearing/snow_golem"),
        interact: Some(|mob, item, rng| {
            if item.name() != "minecraft:shears" || mob.state[0] == 0 {
                return None;
            }
            mob.state[0] = 0;
            mob.sync.dirty = true;
            Some(MobInteraction {
                shearing: Some(Shearing {
                    drop_height: mob.ty.eye_height,
                    convert_to: None,
                }),
                drops: rng.shear(mob),
                sound: "minecraft:entity.snow_golem.shear",
                pitch: 1.,
                tool_damage: 1,
                consume: false,
            })
        }),
        read_field: Some(|mob, key, value| {
            if key != "Pumpkin" {
                return false;
            }
            mob.state[0] = if value.as_byte() == Some(0) { 0 } else { 16 };
            true
        }),
        write_fields: Some(|mob, n| {
            n.insert("Pumpkin", mob.state[0] != 0);
        }),
        metadata: Some(|mob, v| v.push((16, EntityData::Byte(mob.state[0])))),
        ..MobHooks::DEFAULT
    },
    ..IRON_GOLEM
};
