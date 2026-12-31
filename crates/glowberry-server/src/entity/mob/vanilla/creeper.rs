use super::*;
use hostile::{Despawn, Hostile, PlayerTargeting};

const POWERED: u8 = 1;
const IGNITED: u8 = 2;
const SWELLING: u8 = 4;
const TOOK_HEAD: u8 = 8;
const DEFAULT_FUSE: i16 = 30;
const DEFAULT_RADIUS: i8 = 3;

pub(super) static CREEPER: MobType = MobType {
    attributes: &[(Attribute::AttackDamage, 2.)],
    riding: &Riding::DEFAULT,
    translation: "entity.minecraft.creeper",
    max_health: 20.0,
    width: 0.6_f32 as f64,
    height: 1.7_f32 as f64,
    eye_height: (1.7_f32 * 0.85) as f64,
    speed: 0.25,
    navigation: &navigation::WILD_GROUND,
    follow_range: 16.0,
    panic_speed: 0.0,
    tempt_speed: 0.0,
    breeding: None,
    natural_spawn: Some(NaturalSpawn::MONSTER),
    hostile: Some(Hostile {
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
        armour: 0.0,
        experience: 5,
    }),
    food: None,
    tempt_item: None,
    tracking_range: 128.0,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: {
        let [lo, hi] = DEFAULT_FUSE.to_ne_bytes();
        [lo, hi, 0, 0, DEFAULT_RADIUS as u8]
    },
    sounds: &MobSounds {
        ambient: "",
        hurt: "minecraft:entity.creeper.hurt",
        death: "minecraft:entity.creeper.death",
        ..MobSounds::BLOCK
    },
    hooks: MobHooks {
        golem_target: GolemTarget::SnowOnly,
        melee_check_interval: 20,
        land_stroll: LandStroll::Climb,
        avoids: Some((6., |mob| {
            use companions::Companion::{Cat, Ocelot};
            matches!(mob.ty.hooks.companion(), Some(Cat | Ocelot))
        })),
        metadata: Some(metadata),
        kill_drop: Some(crate::game::Game::creeper_head),
        read_field: Some(read),
        write_fields: Some(write),
        before_tick: Some(advance_fuse),
        hostile_pursuit: Some(pursue),
        landed: Some(landed),
        interact: Some(ignite),
        ..MobHooks::DEFAULT
    },
};

fn metadata(mob: &Mob, values: &mut Metadata<'_>) {
    use glowberry_protocol::packets::play::{CREEPER_IGNITED, CREEPER_POWERED, CREEPER_SWELL};
    values.extend([
        (
            CREEPER_SWELL,
            EntityData::VarInt(if has(mob, SWELLING) { 1 } else { -1 }),
        ),
        (CREEPER_POWERED, EntityData::Bool(has(mob, POWERED))),
        (CREEPER_IGNITED, EntityData::Bool(has(mob, IGNITED))),
    ]);
}

fn has(mob: &Mob, flag: u8) -> bool {
    mob.variant & flag != 0
}

fn set(mob: &mut Mob, flag: u8, value: bool) {
    if has(mob, flag) != value {
        // Creepers have no appearance registry, so this byte holds their flags.
        mob.variant ^= flag;
        mob.sync.dirty = true;
    }
}

pub fn can_take_head(mob: &Mob) -> bool {
    has(mob, POWERED) && !has(mob, TOOK_HEAD)
}

pub fn took_head(mob: &mut Mob) {
    mob.variant |= TOOK_HEAD;
}

pub fn charge(mob: &mut Mob) {
    set(mob, POWERED, true);
}

fn fuse(mob: &Mob) -> i16 {
    i16::from_ne_bytes([mob.state[0], mob.state[1]])
}

fn swell(mob: &Mob) -> i16 {
    i16::from_ne_bytes([mob.state[2], mob.state[3]])
}

fn set_swell(mob: &mut Mob, ticks: i16) {
    mob.state[2..4].copy_from_slice(&ticks.to_ne_bytes());
}

fn read(mob: &mut Mob, key: &str, value: &Tag) -> bool {
    match key {
        "powered" => set(mob, POWERED, value.as_bool().unwrap_or(false)),
        "ignited" => set(mob, IGNITED, value.as_bool().unwrap_or(false)),
        "Fuse" => {
            mob.state[..2].copy_from_slice(&value.as_short().unwrap_or(DEFAULT_FUSE).to_ne_bytes())
        }
        "ExplosionRadius" => mob.state[4] = value.as_byte().unwrap_or(DEFAULT_RADIUS) as u8,
        _ => return false,
    }
    true
}

fn write(mob: &Mob, nbt: &mut Compound) {
    nbt.insert("powered", has(mob, POWERED));
    nbt.insert("ignited", has(mob, IGNITED));
    nbt.insert("Fuse", fuse(mob));
    nbt.insert("ExplosionRadius", mob.state[4] as i8);
}

fn advance_fuse(mob: &mut Mob) -> Option<MobAction> {
    if has(mob, IGNITED) {
        set(mob, SWELLING, true);
    }
    let ticks = swell(mob);
    let swelling = has(mob, SWELLING);
    let next = ticks.saturating_add(if swelling { 1 } else { -1 }).max(0);
    set_swell(mob, next);
    let just_primed = swelling && ticks == 0;
    if next >= fuse(mob) {
        let radius = f32::from(mob.state[4] as i8);
        let power = if has(mob, POWERED) {
            radius * 2.0
        } else {
            radius
        };
        Some(MobAction::Explode { power, just_primed })
    } else if just_primed {
        Some(MobAction::PrimeFuse)
    } else {
        None
    }
}

fn pursue(
    mob: &mut Mob,
    update: bool,
    distance: Option<f64>,
    visible: &dyn Fn(&Mob) -> bool,
) -> bool {
    if has(mob, IGNITED) {
        return false;
    }
    let swelling = has(mob, SWELLING);
    let active = swelling || (update && distance.is_some_and(|dist| dist < 9.0));
    if active {
        if !swelling {
            mob.reset_navigation();
        }
        set(
            mob,
            SWELLING,
            distance.is_some_and(|dist| dist <= 49.0) && visible(mob),
        );
    }
    !active
}

fn landed(mob: &mut Mob, distance: f64) {
    let ticks = swell(mob).saturating_add((distance * 1.5) as i16);
    set_swell(mob, ticks.min(fuse(mob).saturating_sub(5)));
}

fn ignite(
    mob: &mut Mob,
    item: ItemId,
    rng: &mut dyn crate::loot::InteractionRandom,
) -> Option<MobInteraction> {
    let (sound, tool_damage, consume) = match item.name() {
        "minecraft:flint_and_steel" => ("minecraft:item.flintandsteel.use", 1, false),
        "minecraft:fire_charge" => ("minecraft:item.firecharge.use", 0, true),
        _ => return None,
    };
    set(mob, IGNITED, true);
    Some(MobInteraction {
        shearing: None,
        drops: SmallVec::new(),
        sound,
        pitch: rng.fraction() * 0.4 + 0.8,
        tool_damage,
        consume,
    })
}

#[cfg(test)]
mod tests {
    use bytes::BytesMut;
    use glowberry_protocol::{Clientbound, packets::play::SetEntityData};

    use super::*;
    use crate::entity::saved::{self, StoredEntity};

    #[test]
    fn charged_ignited_snbt_round_trips_and_sends_vanilla_metadata() {
        let registry = MobRegistry::vanilla();
        let mut nbt = Compound::new()
            .with("powered", true)
            .with("ignited", true)
            .with("Fuse", 3_i16)
            .with("ExplosionRadius", 4_i8);
        let Some(StoredEntity::Mob(mut mob)) = saved::summoned(
            "minecraft:creeper",
            [0.5, -60.0, 0.5],
            42,
            &mut nbt,
            &registry,
        ) else {
            panic!("expected a registered creeper")
        };
        assert!(matches!(advance_fuse(&mut mob), Some(MobAction::PrimeFuse)));
        let mut values = Metadata::new();
        metadata(&mob, &mut values);
        let mut output = BytesMut::new();
        SetEntityData {
            entity_id: 7,
            values: &values,
        }
        .write(&mut output);
        // The 26.3 probe writes the same entity data, without the packet id.
        assert_eq!(output.as_ref(), [7, 16, 1, 1, 17, 8, 1, 18, 8, 1, 0xff]);
        assert!(advance_fuse(&mut mob).is_none());
        assert!(matches!(
            advance_fuse(&mut mob),
            Some(MobAction::Explode { power: 8.0, .. })
        ));
        let saved = StoredEntity::Mob(mob).into_nbt().unwrap();
        for key in ["powered", "ignited", "Fuse", "ExplosionRadius"] {
            assert_eq!(nbt.get(key), saved.get(key), "{key}");
        }
    }
}
