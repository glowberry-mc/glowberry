use glowberry_data::tags;
use std::sync::{Arc, OnceLock};

use super::*;
use crate::entity::saved::{read_uuid, uuid_words};
use hostile::{Baby, Despawn, Hostile, Melee, PlayerTargeting};

pub const ZOMBIFIED: &str = "minecraft:zombified_piglin";

pub(super) static ZOMBIFIED_PIGLIN: MobType = MobType {
    attributes: &[(Attribute::SpawnReinforcements, 0.)],
    riding: &Riding {
        height: |_| 2.,
        ..UNDEAD_RIDER
    },
    translation: "entity.minecraft.zombified_piglin",
    max_health: 20.0,
    width: 0.6_f32 as f64,
    height: 1.95_f32 as f64,
    eye_height: 1.79_f32 as f64,
    speed: 0.23_f32 as f64,
    navigation: &navigation::FARM_GROUND,
    follow_range: 35.0,
    breeding: None,
    panic_speed: 0.0,
    tempt_speed: 0.0,
    hostile: Some(Hostile {
        targeting: PlayerTargeting {
            search_interval: 5,
            unseen_updates: 150,
            disguise: None,
            min_range: 0.,
        },
        despawn: Despawn::MONSTER,
        melee: Some(Melee {
            damage: 5.0,
            speed: 1.0,
            interval: 20,
            reach: 0.828_285_648_512_600_4,
            raise_arms_after: 5,
        }),
        ranged: None,
        burns_in_daylight: false,
        water_breathing: true,
        baby: Some(Baby {
            dimensions: [0.49_f32 as f64, 0.98_f32 as f64, 0.78_f32 as f64],
            speed_multiplier: 1.5,
            experience_multiplier: 2.5,
        }),
        armour: 2.0,
        experience: 5,
    }),
    natural_spawn: Some(NaturalSpawn::NetherMonster {
        baby_group_chance: 0.05,
    }),
    food: None,
    tempt_item: None,
    tracking_range: 128.0,
    fall_damage: true,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &sounds!("zombified_piglin"),
    hooks: MobHooks {
        neutral: Some(NeutralAnger {
            universal_reset_on_hit: true,
            ..NeutralAnger::DEFAULT
        }),
        metadata: Some(|mob, values| values.push((16, EntityData::Bool(mob.age < 0)))),
        read_field: Some(|mob, key, value| match key {
            "IsBaby" => {
                mob.age = if value.as_bool().unwrap_or(false) {
                    BABY_AGE
                } else {
                    0
                };
                true
            }
            "CanBreakDoors" => *value == Tag::Byte(0),
            "DrownedConversionTime" | "InWaterTime" => *value == Tag::Int(-1),
            "anger_end_time" => *value == Tag::Long(-1),
            _ => false,
        }),
        write_fields: Some(|mob, nbt| {
            nbt.insert("IsBaby", mob.age < 0);
            nbt.insert("CanBreakDoors", false);
            nbt.insert("DrownedConversionTime", -1_i32);
            nbt.insert("InWaterTime", -1_i32);
            nbt.insert("anger_end_time", -1_i64);
        }),
        summoned: Some(|mob, nbt, _| {
            if !nbt.contains("equipment") {
                equip_zombified(mob);
            }
        }),
        generated: Some(|mob, _, _, random| {
            if random.next_f32() < 0.05 {
                equip_spear(mob);
            } else {
                equip_zombified(mob);
            }
        }),
        speed_bonus: Some(|mob| {
            if mob.age >= 0 && mob.goal_target != 0 {
                0.05
            } else {
                0.0
            }
        }),
        fire_immune: true,
        ..MobHooks::DEFAULT
    },
};

pub(crate) fn equip_zombified(mob: &mut Mob) {
    static SWORD: OnceLock<Arc<Compound>> = OnceLock::new();
    equip_mainhand(mob, &SWORD, "minecraft:golden_sword");
}

pub(crate) fn equip_spear(mob: &mut Mob) {
    static SPEAR: OnceLock<Arc<Compound>> = OnceLock::new();
    equip_mainhand(mob, &SPEAR, "minecraft:golden_spear");
}

pub(crate) fn equip_mainhand(mob: &mut Mob, shared: &OnceLock<Arc<Compound>>, name: &str) {
    let default = shared.get_or_init(|| {
        Arc::new(Compound::new().with(
            "equipment",
            Compound::new().with(
                "mainhand",
                Compound::new().with("id", name).with("count", 1_i32),
            ),
        ))
    });
    if let Some(extra) = mob.extra.as_mut() {
        let extra = Arc::make_mut(extra);
        if let Some(equipment) = extra.compound_mut("equipment") {
            equipment.insert(
                "mainhand",
                default
                    .compound("equipment")
                    .unwrap()
                    .get("mainhand")
                    .unwrap()
                    .clone(),
            );
        } else {
            extra.insert("equipment", default.get("equipment").unwrap().clone());
        }
    } else {
        mob.extra = Some(Arc::clone(default));
    }
}

/// Persistent anger state on a neutral mob (`anger_end_time` and optional `angry_at`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Anger {
    /// Specific target UUID, or `None` when universally angry at any player.
    pub target: Option<u128>,
    /// Game tick when anger expires.
    pub until: i64,
}

pub fn anger(mob: &Mob) -> Option<Anger> {
    let extra = mob.extra.as_ref()?;
    let until = extra.long("anger_end_time")?;
    if until < 0 {
        return None;
    }
    Some(Anger {
        target: read_uuid(extra, "angry_at"),
        until,
    })
}

pub fn set_anger(mob: &mut Mob, target: Option<u128>, until: i64) {
    let data = Arc::make_mut(mob.extra.get_or_insert_with(Default::default));
    match target {
        Some(uuid) => {
            data.insert("angry_at", uuid_words(uuid));
        }
        None => {
            data.remove("angry_at");
        }
    }
    data.insert("anger_end_time", until);
}

pub fn clear_anger(mob: &mut Mob) {
    if let Some(extra) = &mut mob.extra {
        let data = Arc::make_mut(extra);
        data.remove("angry_at");
        data.remove("anger_end_time");
        if data.is_empty() {
            mob.extra = None;
        }
    }
}

pub fn renew_anger(mob: &mut Mob, until: i64) {
    if let Some(extra) = &mut mob.extra
        && let Some(Tag::Long(end)) = Arc::make_mut(extra).get_mut("anger_end_time")
    {
        *end = until;
    }
}

pub const HOGLIN: &str = "minecraft:hoglin";
pub const ZOGLIN: &str = "minecraft:zoglin";

const TUSKED_BABY: Baby = Baby {
    dimensions: [0.75, 0.85_f32 as f64, 0.625],
    speed_multiplier: 1.0,
    experience_multiplier: 1.0,
};

const TUSKED_HOSTILE: Hostile = Hostile {
    targeting: PlayerTargeting {
        search_interval: 5,
        unseen_updates: 30,
        disguise: None,
        min_range: 0.,
    },
    despawn: Despawn::MONSTER,
    melee: Some(Melee {
        damage: 6.0,
        speed: 1.0,
        interval: 40,
        reach: 0.828_285_648_512_600_4,
        raise_arms_after: u8::MAX,
    }),
    ranged: None,
    burns_in_daylight: false,
    water_breathing: false,
    baby: Some(TUSKED_BABY),
    armour: 0.0,
    experience: 5,
};

pub(super) const HOGLIN_TYPE: MobType = MobType {
    attributes: &[(Attribute::AttackKnockback, 1.)],
    riding: &Riding {
        height: |_| 1.49375,
        ..Riding::ANIMAL
    },
    translation: "entity.minecraft.hoglin",
    max_health: 40.0,
    width: 1.396_484_375,
    height: 1.4_f32 as f64,
    eye_height: (1.4_f32 * 0.85) as f64,
    speed: 0.3_f32 as f64,
    navigation: &navigation::FARM_GROUND,
    follow_range: 16.0,
    panic_speed: 0.0,
    tempt_speed: 0.0,
    breeding: Some(Breeding {
        baby_width: TUSKED_BABY.dimensions[0],
        baby_height: TUSKED_BABY.dimensions[1],
        baby_eye_height: TUSKED_BABY.dimensions[2],
        follow_speed: 0.6,
        offspring: |child, _, _, _, _| {
            Arc::make_mut(child.extra.get_or_insert_with(Default::default))
                .insert("PersistenceRequired", true);
        },
        eating_sound: None,
    }),
    hostile: Some(Hostile {
        baby: Some(Baby {
            experience_multiplier: 0.6,
            ..TUSKED_BABY
        }),
        ..TUSKED_HOSTILE
    }),
    natural_spawn: Some(NaturalSpawn::NetherMonster {
        baby_group_chance: 0.0,
    }),
    food: Some(tags::item::HOGLIN_FOOD),
    tempt_item: None,
    tracking_range: 128.0,
    fall_damage: true,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &sounds!("hoglin"),
    hooks: MobHooks {
        knockback_resistance: 0.6_f32 as f64,
        metadata: Some(|mob, values| {
            values.extend([
                (16, EntityData::Bool(mob.age < 0)),
                (17, EntityData::Bool(immune_to_conversion(mob))),
            ]);
        }),
        read_field: Some(|mob, key, value| match key {
            "CannotBeHunted" => {
                mob.state[2] |= u8::from(value.as_bool().unwrap_or(false)) << 1;
                true
            }
            _ => read_conversion(mob, key, value),
        }),
        write_fields: Some(|mob, nbt| {
            write_conversion(mob, nbt);
            nbt.insert("CannotBeHunted", mob.state[2] & 2 != 0);
        }),
        generated: Some(|mob, _, _, random| {
            if random.next_f32() < 0.25 {
                mob.set_age(BABY_AGE);
            }
        }),
        ..MobHooks::DEFAULT
    },
};

pub(super) static ZOGLIN_TYPE: MobType = MobType {
    translation: "entity.minecraft.zoglin",
    breeding: None,
    hostile: Some(TUSKED_HOSTILE),
    natural_spawn: None,
    food: None,
    sounds: &sounds!("zoglin"),
    hooks: MobHooks {
        knockback_resistance: 0.6_f32 as f64,
        metadata: Some(|mob, values| values.push((16, EntityData::Bool(mob.age < 0)))),
        read_field: Some(read_baby),
        write_fields: Some(write_baby),
        fire_immune: true,
        ..MobHooks::DEFAULT
    },
    ..HOGLIN_TYPE
};

fn read_baby(mob: &mut Mob, key: &str, value: &Tag) -> bool {
    if key != "IsBaby" {
        return false;
    }
    mob.age = if value.as_bool().unwrap_or(false) {
        BABY_AGE
    } else {
        0
    };
    true
}

fn write_baby(mob: &Mob, nbt: &mut Compound) {
    nbt.insert("IsBaby", mob.age < 0);
}

fn read_conversion(mob: &mut Mob, key: &str, value: &Tag) -> bool {
    match key {
        "TimeInOverworld" => {
            set_conversion_time(mob, value.as_int().unwrap_or(0).clamp(0, 301) as u16)
        }
        "IsImmuneToZombification" => {
            mob.state[2] |= u8::from(value.as_bool().unwrap_or(false));
        }
        _ => return false,
    }
    true
}

fn write_conversion(mob: &Mob, nbt: &mut Compound) {
    nbt.insert("TimeInOverworld", i32::from(conversion_time(mob)));
    nbt.insert("IsImmuneToZombification", immune_to_conversion(mob));
}

pub fn immune_to_conversion(mob: &Mob) -> bool {
    mob.state[2] & 1 != 0
}

pub fn conversion_time(mob: &Mob) -> u16 {
    u16::from_ne_bytes(mob.state[..2].try_into().unwrap())
}

pub fn set_conversion_time(mob: &mut Mob, ticks: u16) {
    mob.state[..2].copy_from_slice(&ticks.to_ne_bytes());
}

pub const PIGLIN: &str = "minecraft:piglin";
pub const CROSSBOW: &str = "minecraft:crossbow";
pub const INGOT: &str = "minecraft:gold_ingot";
pub const ADMIRES: &str = "minecraft:admiring_item";
pub const ADMIRE_DISABLED: &str = "minecraft:admiring_disabled";
pub const ANGRY_AT: &str = "minecraft:angry_at";

pub(super) const PIGLIN_HOSTILE: Hostile = Hostile {
    targeting: PlayerTargeting {
        search_interval: 3,
        unseen_updates: 30,
        disguise: Some("minecraft:piglin_head"),
        min_range: 0.,
    },
    despawn: Despawn {
        in_peaceful: false,
        ..Despawn::MONSTER
    },
    melee: Some(Melee {
        damage: 5.0,
        speed: 1.0,
        interval: 20,
        reach: 0.828_285_648_512_600_4,
        raise_arms_after: 0,
    }),
    ranged: Some(hostile::Ranged {
        weapon: CROSSBOW,
        projectile: &crate::entity::projectile::ARROW,
        ammunition: |_| crate::entity::arrow::plain_arrow(),
        range: 8.0,
        speed: 1.0,
        draw: 25,
        intervals: [0, 0],
        velocity: 1.6,
        aim_lift: 0.2_f32 as f64,
        base_damage: |_, _| 2.0,
        spread: |difficulty| f32::from(14 - difficulty as u8 * 4),
        sound: "minecraft:item.crossbow.shoot",
    }),
    burns_in_daylight: false,
    water_breathing: false,
    baby: Some(Baby {
        dimensions: [0.49_f32 as f64, 0.98_f32 as f64, 0.78_f32 as f64],
        speed_multiplier: 1.0 + 0.2_f32 as f64,
        experience_multiplier: 1.0,
    }),
    armour: 0.0,
    experience: 5,
};

pub(super) const PIGLIN_TYPE: MobType = MobType {
    attributes: &[],
    riding: &Riding {
        height: |_| 2.0125,
        ..SKELETON_RIDER
    },
    translation: "entity.minecraft.piglin",
    max_health: 16.0,
    width: 0.6_f32 as f64,
    height: 1.95_f32 as f64,
    eye_height: 1.79_f32 as f64,
    speed: 0.35_f32 as f64,
    navigation: &navigation::FARM_GROUND,
    follow_range: 16.0,
    panic_speed: 0.0,
    tempt_speed: 0.0,
    breeding: None,
    hostile: Some(PIGLIN_HOSTILE),
    natural_spawn: Some(NaturalSpawn::NetherMonster {
        baby_group_chance: 0.0,
    }),
    food: None,
    tempt_item: None,
    tracking_range: 128.0,
    fall_damage: true,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &sounds!("piglin"),
    hooks: MobHooks {
        can_target_player: Some(crate::game::mobs::nether::piglin_may_target),
        metadata: Some(|mob, values| {
            values.extend([
                (16, EntityData::Bool(immune_to_conversion(mob))),
                (17, EntityData::Bool(mob.age < 0)),
                (18, EntityData::Bool(mob.state[3] != 0)),
            ]);
        }),
        read_field: Some(|mob, key, value| match key {
            "CannotHunt" => {
                mob.state[2] |= u8::from(value.as_bool().unwrap_or(false)) << 1;
                true
            }
            _ => read_baby(mob, key, value) || read_conversion(mob, key, value),
        }),
        write_fields: Some(|mob, nbt| {
            write_baby(mob, nbt);
            write_conversion(mob, nbt);
            nbt.insert("CannotHunt", mob.state[2] & 2 != 0);
            nbt.insert("Inventory", Vec::<Tag>::new());
        }),
        picks_up_loot: true,
        generated: Some(generated_piglin),
        summoned: Some(|mob, nbt, rng| {
            if mob.age >= 0 && !nbt.contains("equipment") {
                equip_piglin(mob, rng.below(2) == 0);
            }
        }),
        ..MobHooks::DEFAULT
    },
};

fn generated_piglin(
    mob: &mut Mob,
    _: u16,
    _: glowberry_anvil::Difficulty,
    random: &mut FeatureRandom,
) {
    if random.next_f32() < 0.2 {
        mob.set_age(BABY_AGE);
        return;
    }
    if random.below(2) == 0 {
        equip_piglin(mob, true);
    } else if random.next_f32() < 0.1 {
        equip_spear(mob);
    } else {
        equip_piglin(mob, false);
    }
    for (slot, item) in [
        ("head", "minecraft:golden_helmet"),
        ("chest", "minecraft:golden_chestplate"),
        ("legs", "minecraft:golden_leggings"),
        ("feet", "minecraft:golden_boots"),
    ] {
        if random.next_f32() < 0.1 {
            Arc::make_mut(mob.extra.as_mut().unwrap())
                .compound_mut("equipment")
                .unwrap()
                .insert(slot, Compound::new().with("id", item).with("count", 1_i32));
        }
    }
}

pub fn equip_piglin(mob: &mut Mob, crossbow: bool) {
    static SWORD: OnceLock<Arc<Compound>> = OnceLock::new();
    static BOW: OnceLock<Arc<Compound>> = OnceLock::new();
    if crossbow {
        equip_mainhand(mob, &BOW, CROSSBOW);
    } else {
        equip_mainhand(mob, &SWORD, "minecraft:golden_sword");
    }
}

pub fn memory<'a>(mob: &'a Mob, name: &str) -> Option<&'a Compound> {
    mob.extra
        .as_ref()?
        .compound("Brain")?
        .compound("memories")?
        .compound(name)
}

fn compound_child<'a>(parent: &'a mut Compound, name: &str) -> &'a mut Compound {
    if parent.compound(name).is_none() {
        parent.insert(name, Compound::new());
    }
    parent.compound_mut(name).unwrap()
}

pub fn remember(mob: &mut Mob, name: &str, value: impl Into<Tag>, ttl: Option<i64>) {
    let extra = Arc::make_mut(mob.extra.get_or_insert_with(Default::default));
    let brain = compound_child(extra, "Brain");
    let memories = compound_child(brain, "memories");
    let mut entry = Compound::new().with("value", value);
    if let Some(ttl) = ttl {
        entry.insert("ttl", ttl);
    }
    memories.insert(name, entry);
}

pub fn tick_memory(mob: &mut Mob, name: &str) -> bool {
    let Some(ttl) = memory(mob, name).and_then(|memory| memory.long("ttl")) else {
        return false;
    };
    let memories = Arc::make_mut(mob.extra.as_mut().unwrap())
        .compound_mut("Brain")
        .unwrap()
        .compound_mut("memories")
        .unwrap();
    if ttl <= 1 {
        memories.remove(name);
        true
    } else {
        *memories.compound_mut(name).unwrap().get_mut("ttl").unwrap() = Tag::Long(ttl - 1);
        false
    }
}

pub fn forget(mob: &mut Mob, name: &str) {
    if memory(mob, name).is_some() {
        Arc::make_mut(mob.extra.as_mut().unwrap())
            .compound_mut("Brain")
            .unwrap()
            .compound_mut("memories")
            .unwrap()
            .remove(name);
    }
}

pub fn set_offhand(mob: &mut Mob, stack: &ItemStack) {
    let extra = Arc::make_mut(mob.extra.get_or_insert_with(Default::default));
    let equipment = compound_child(extra, "equipment");
    if let Some(stack) = stack.to_nbt(|_| {}) {
        equipment.insert("offhand", stack);
    } else {
        equipment.remove("offhand");
    }
}

pub fn store_loved_item(mob: &mut Mob, stack: ItemStack) -> ItemStack {
    let Some(saved) = stack.to_nbt(|_| {}) else {
        return stack;
    };
    let extra = Arc::make_mut(mob.extra.get_or_insert_with(Default::default));
    let max = i32::from(stack.item().max_stack_size());
    let mut left = stack.count();
    if let Some(Tag::List(inventory)) = extra.get_mut("Inventory") {
        for entry in inventory.iter_mut().filter_map(Tag::as_compound_mut) {
            if entry.str("id") == Some(stack.item().name())
                && entry.get("components") == saved.get("components")
            {
                let count = entry.int("count").unwrap_or(1);
                let moved = left.min(max.saturating_sub(count).max(0));
                if moved > 0 {
                    entry.insert("count", count + moved);
                    left -= moved;
                }
                if left == 0 {
                    return ItemStack::EMPTY;
                }
            }
        }
    }
    let mut inventory = extra.list("Inventory").unwrap_or_default().to_vec();
    if inventory.len() >= 8 {
        return stack.with_count(left);
    }
    inventory.push(Tag::compound(saved.with("count", left)));
    extra.insert("Inventory", inventory);
    ItemStack::EMPTY
}

pub const BRUTE: &str = "minecraft:piglin_brute";
pub const BRUTE_HOME: &str = "minecraft:home";

pub(super) static BRUTE_TYPE: MobType = MobType {
    riding: &Riding::DEFAULT,
    translation: "entity.minecraft.piglin_brute",
    max_health: 50.0,
    follow_range: 12.0,
    hostile: Some(Hostile {
        targeting: PlayerTargeting {
            disguise: None,
            ..PIGLIN_HOSTILE.targeting
        },
        despawn: Despawn::MONSTER,
        melee: Some(Melee {
            damage: 7.0,
            speed: 1.0,
            interval: 20,
            reach: 0.828_285_648_512_600_4,
            raise_arms_after: 0,
        }),
        ranged: None,
        baby: None,
        experience: 20,
        ..PIGLIN_HOSTILE
    }),
    natural_spawn: None,
    sounds: &sounds!("piglin_brute"),
    hooks: MobHooks {
        metadata: Some(|mob, values| {
            values.push((16, EntityData::Bool(immune_to_conversion(mob))))
        }),
        read_field: Some(read_conversion),
        write_fields: Some(write_conversion),
        picks_up_loot: true,
        summoned: Some(|mob, nbt, _| {
            if !nbt.contains("equipment") {
                equip_brute(mob);
            }
        }),
        ..MobHooks::DEFAULT
    },
    ..PIGLIN_TYPE
};

pub fn equip_brute(mob: &mut Mob) {
    static AXE: OnceLock<Arc<Compound>> = OnceLock::new();
    equip_mainhand(mob, &AXE, "minecraft:golden_axe");
}
