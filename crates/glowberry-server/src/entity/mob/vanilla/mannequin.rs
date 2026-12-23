//! A figure in a player's shape. It takes damage, effects and equipment as any
//! mob does and has no will of its own. Vanilla never looks its profile up, so
//! neither does this.
//!
//! The pose, hand, layers and flags fit inline. The profile and description
//! stay as they were saved with the rest of the unusual NBT.
use super::*;
use crate::inventory::equipment;
use std::sync::LazyLock;

use glowberry_data::EquipmentSlot;
use glowberry_protocol::{
    codec::valid_identifier,
    packets::{
        block::BlockPos,
        config::MainHand,
        play::{self, EntityPose},
    },
};

pub const NAME: &str = "minecraft:mannequin";

const POSE: usize = 0;
/// The skin layers that are hidden.
const LAYERS: usize = 1;
const FLAGS: usize = 2;
const LEFT: u8 = 1;
const UNLABELLED: u8 = 2;
/// Whether it stood in water on its last turn. Not saved.
const WET: u8 = 4;
const GLIDING: u8 = 8;
/// Set once it has been killed, which shows as a pose of its own and isn't saved.
const DYING: usize = 3;

const POSES: [(&str, EntityPose); 5] = [
    ("standing", EntityPose::Standing),
    ("crouching", EntityPose::Crouching),
    ("swimming", EntityPose::Swimming),
    ("fall_flying", EntityPose::FallFlying),
    ("sleeping", EntityPose::Sleeping),
];
const PARTS: [&str; 7] = [
    "cape",
    "jacket",
    "left_sleeve",
    "right_sleeve",
    "left_pants_leg",
    "right_pants_leg",
    "hat",
];

/// What a command may set. Vanilla drops anything else.
const FIELDS: [&str; 45] = [
    "id",
    "UUID",
    "Pos",
    "Motion",
    "Rotation",
    "OnGround",
    "fall_distance",
    "Fire",
    "Air",
    "Invulnerable",
    "PortalCooldown",
    "NoGravity",
    "Silent",
    "Glowing",
    "HasVisualFire",
    "TicksFrozen",
    "Tags",
    "data",
    "CustomName",
    "CustomNameVisible",
    "Passengers",
    "Health",
    "HurtTime",
    "DeathTime",
    "AbsorptionAmount",
    "active_effects",
    "attributes",
    "Brain",
    "FallFlying",
    "current_impulse_context_reset_grace_time",
    "current_explosion_impact_pos",
    "equipment",
    "last_hurt_by_mob",
    "last_hurt_by_player",
    "last_hurt_by_player_memory_time",
    "ticks_since_last_hurt_by_mob",
    "locator_bar_icon",
    "sleeping_pos",
    "profile",
    "pose",
    "main_hand",
    "hidden_layers",
    "immovable",
    "description",
    "hide_description",
];

fn pose(mob: &Mob) -> EntityPose {
    if mob.state[DYING] != 0 {
        return EntityPose::Dying;
    }
    POSES[usize::from(mob.state[POSE])].1
}

fn dimensions(mob: &Mob) -> [f64; 3] {
    let [width, height, eyes] = match pose(mob) {
        EntityPose::Crouching => [0.6_f32, 1.5, 1.27],
        EntityPose::Swimming | EntityPose::FallFlying => [0.6, 0.6, 0.4],
        EntityPose::Sleeping => [0.2; 3],
        EntityPose::Dying => [0.2, 0.2, 1.62],
        _ => [0.6, 1.8, 1.62],
    };
    [width, height, eyes].map(f64::from)
}

fn read(mob: &mut Mob, key: &str, tag: &Tag) -> bool {
    let set = |mob: &mut Mob, bit, on: Option<bool>| {
        mob.state[FLAGS] |= if on == Some(true) { bit } else { 0 };
        on.is_some()
    };
    match key {
        "pose" => {
            let named = |name| POSES.iter().position(|pose| Some(pose.0) == name);
            named(tag.as_str()).is_some_and(|index| {
                mob.state[POSE] = index as u8;
                true
            })
        }
        "main_hand" => {
            let left = match tag.as_str() {
                Some("left") => Some(true),
                Some("right") => Some(false),
                _ => None,
            };
            set(mob, LEFT, left)
        }
        "hidden_layers" => {
            let names = tag.as_list().unwrap_or_default();
            let hidden = names.iter().filter_map(|name| part(name.as_str()?));
            mob.state[LAYERS] = hidden.fold(0, |all, part| all | 1 << part);
            *tag == layers(mob)
        }
        "immovable" => {
            mob.no_ai = tag.as_bool() == Some(true);
            tag.as_bool().is_some()
        }
        "hide_description" => set(mob, UNLABELLED, tag.as_bool()),
        "FallFlying" => set(mob, GLIDING, tag.as_bool()),
        "profile" => tag.as_compound().is_some_and(|profile| profile.is_empty()),
        _ => false,
    }
}

fn part(name: &str) -> Option<usize> {
    PARTS.iter().position(|part| *part == name)
}

fn layers(mob: &Mob) -> Tag {
    let hidden = PARTS.iter().enumerate();
    let hidden = hidden.filter(|(index, _)| mob.state[LAYERS] & 1 << index != 0);
    hidden
        .map(|(_, name)| Tag::from(*name))
        .collect::<Vec<_>>()
        .into()
}

fn write(mob: &Mob, nbt: &mut Compound) {
    let flag = |bit| mob.state[FLAGS] & bit != 0;
    nbt.insert("profile", Compound::new());
    nbt.insert("hidden_layers", layers(mob));
    nbt.insert("main_hand", if flag(LEFT) { "left" } else { "right" });
    nbt.insert("immovable", mob.no_ai);
    if mob.state[DYING] == 0 {
        nbt.insert("pose", POSES[usize::from(mob.state[POSE])].0);
    }
    if flag(GLIDING) {
        nbt.insert("FallFlying", true);
    }
    if flag(UNLABELLED) {
        nbt.insert("hide_description", true);
    }
}

fn metadata<'a>(mob: &'a Mob, values: &mut Metadata<'a>) {
    static NOBODY: LazyLock<Compound> = LazyLock::new(Compound::new);
    static LABEL: LazyLock<Tag> = LazyLock::new(|| {
        let key = "entity.minecraft.mannequin.label";
        Compound::new().with("translate", key).into()
    });
    let saved = |key| mob.extra.as_ref().and_then(|extra| extra.get(key));
    let flag = |bit| mob.state[FLAGS] & bit != 0;
    let profile = saved("profile").and_then(Tag::as_compound);
    let hand = match flag(LEFT) {
        true => MainHand::Left,
        false => MainHand::Right,
    };
    let label = (!flag(UNLABELLED)).then(|| saved("description").unwrap_or(&*LABEL));
    if let Some([x, y, z]) = bed(mob) {
        let at = Some(BlockPos::new(x, y, z));
        values.push((play::LIVING_SLEEPING_POS, EntityData::OptionalBlockPos(at)));
    }
    values.extend([
        (play::ENTITY_POSE, EntityData::Pose(pose(mob))),
        (play::FIGURE_MAIN_HAND, EntityData::MainHand(hand)),
        (
            play::FIGURE_LAYERS,
            EntityData::Byte(0x7f & !mob.state[LAYERS]),
        ),
        (
            play::MANNEQUIN_PROFILE,
            EntityData::Profile(profile.unwrap_or(&NOBODY)),
        ),
        (play::MANNEQUIN_IMMOVABLE, EntityData::Bool(mob.no_ai)),
        (play::MANNEQUIN_DESCRIPTION, EntityData::SavedText(label)),
    ]);
}

/// Dying shows as a pose, and gliding among the flags every entity has.
fn changed<'a>(mob: &'a Mob, values: &mut Metadata<'a>) {
    if mob.state[DYING] != 0 {
        values.push((play::ENTITY_POSE, EntityData::Pose(EntityPose::Dying)));
    }
    if gliding(mob) {
        for (_, value) in values
            .iter_mut()
            .filter(|v| v.0 == play::ENTITY_SHARED_FLAGS)
        {
            if let EntityData::Byte(flags) = value {
                *flags |= 1 << 7;
            }
        }
    }
}

pub(crate) fn gliding(mob: &Mob) -> bool {
    mob.state[FLAGS] & GLIDING != 0
}

/// Glides for a tick, if it still has the wings and the air for it. Looking
/// level or down trades height for speed, and looking up the other way round.
fn soar(mob: &mut Mob, gravity: f64) -> bool {
    if !gliding(mob) {
        return false;
    }
    let winged = !mob.on_ground
        && mob.vehicle == 0
        && mob.effects.level("minecraft:levitation") == 0
        && equipment::glides(&mob.equipment("chest"), EquipmentSlot::Chest);
    if !winged {
        mob.state[FLAGS] &= !GLIDING;
        mob.sync.dirty = true;
        return false;
    }
    let pitch = mob.pitch.to_radians();
    let [x, z] = physics::heading(mob.yaw).map(f64::from);
    let level = f64::from(pitch.cos());
    let ahead = [x * level, z * level];
    let lift = level * level;
    let speed = mob.vel[0].hypot(mob.vel[2]);
    let [vx, vy, vz] = &mut mob.vel;
    *vy += gravity * (lift * 0.75 - 1.);
    if *vy < 0. && level > 0. {
        let gain = *vy * -0.1 * lift;
        *vx += ahead[0] * gain / level;
        *vy += gain;
        *vz += ahead[1] * gain / level;
    }
    if pitch < 0. && level > 0. {
        let climb = speed * f64::from(-pitch.sin()) * 0.04;
        *vx -= ahead[0] * climb / level;
        *vy += climb * 3.2;
        *vz -= ahead[1] * climb / level;
    }
    if level > 0. {
        *vx += (ahead[0] / level * speed - *vx) * 0.1;
        *vz += (ahead[1] / level * speed - *vz) * 0.1;
    }
    *vx *= f64::from(0.99_f32);
    *vy *= f64::from(0.98_f32);
    *vz *= f64::from(0.99_f32);
    true
}

/// Notes whether it is in water, and says whether it has just gone in.
pub(crate) fn soak(mob: &mut Mob, wet: bool) -> bool {
    let before = mob.state[FLAGS];
    mob.state[FLAGS] = before & !WET | if wet { WET } else { 0 };
    wet && before & WET == 0
}

/// The bed it was left asleep in.
pub(crate) fn bed(mob: &Mob) -> Option<[i32; 3]> {
    let at = mob.extra.as_ref()?.get("sleeping_pos")?;
    at.as_int_array()?.try_into().ok()
}

/// Gets it up once its bed has gone.
pub(crate) fn wake_up(mob: &mut Mob) {
    mob.state[POSE] = 0;
    if let Some(extra) = &mut mob.extra {
        Arc::make_mut(extra).remove("sleeping_pos");
    }
}

/// Keeps what vanilla would of a command's data, in the form it saves.
fn tidy(nbt: &mut Compound, kept: Option<&Compound>) {
    let stays = |key: &str, tag: &Tag| kept.is_some_and(|kept| kept.get(key) == Some(tag));
    let fields: Vec<_> = nbt.iter().map(|(key, _)| key.to_owned()).collect();
    for key in fields {
        let Some(tag) = nbt.get(&key).filter(|tag| !stays(&key, tag)) else {
            continue;
        };
        let known = |names: &[&str]| tag.as_str().is_some_and(|name| names.contains(&name));
        let tidied = match key.as_str() {
            "profile" => match (tag, kept.and_then(|kept| kept.get("profile"))) {
                (Tag::String(_) | Tag::Compound(_), _) | (_, None) => {
                    Some(tidy_profile(tag).into())
                }
                (_, kept) => kept.cloned(),
            },
            "description" => crate::game::tidy_text(tag),
            "pose" => known(&POSES.map(|pose| pose.0)).then(|| tag.clone()),
            "main_hand" => known(&["left", "right"]).then(|| tag.clone()),
            "hidden_layers" => tag.as_list().map(|names| {
                let named = |part: &&str| names.iter().any(|name| name.as_str() == Some(part));
                let names = PARTS.into_iter().filter(named).map(Tag::from);
                names.collect::<Vec<_>>().into()
            }),
            "immovable" | "hide_description" => tag.as_bool().map(Tag::from),
            "sleeping_pos" => {
                let cell = tag.as_int_array().is_some_and(|at| at.len() == 3);
                cell.then(|| tag.clone())
            }
            key => FIELDS.contains(&key).then(|| tag.clone()),
        };
        match tidied {
            Some(tag) => drop(nbt.insert(&*key, tag)),
            None => drop(nbt.remove(&key)),
        }
    }
    if let Some(profile) = kept.and_then(|kept| kept.get("profile"))
        && !nbt.contains("profile")
    {
        nbt.insert("profile", profile.clone());
    }
    if nbt.bool("hide_description") == Some(true) {
        nbt.remove("description");
    }
}

/// The parts of a profile that make sense, or none at all with a name longer
/// than a player's. A name alone can stand for the whole.
fn tidy_profile(tag: &Tag) -> Compound {
    let mut tidied = Compound::new();
    let from = match tag {
        Tag::String(_) => &Compound::new().with("name", tag.clone()),
        Tag::Compound(from) => &**from,
        _ => return tidied,
    };
    if let Some(name) = from.str("name") {
        if name.chars().count() > 16 {
            return tidied;
        }
        tidied.insert("name", name);
    }
    if let Some(id) = from.get("id").filter(|id| {
        let words = id.as_int_array();
        words.is_some_and(|words| words.len() == 4)
    }) {
        tidied.insert("id", id.clone());
    }
    let properties: Vec<Tag> = match from.get("properties") {
        Some(Tag::List(list)) => list.iter().filter_map(property).collect(),
        Some(Tag::Compound(named)) => named
            .iter()
            .flat_map(|(name, values)| {
                let values = values.as_list().unwrap_or_default().iter();
                values.filter_map(move |value| {
                    let value = Tag::string(value.as_str()?);
                    let property = Compound::new().with("name", name).with("value", value);
                    Some(property.into())
                })
            })
            .collect(),
        _ => Vec::new(),
    };
    if !properties.is_empty() {
        tidied.insert("properties", properties);
    }
    for key in ["texture", "cape", "elytra"] {
        let Some(name) = from.str(key) else { continue };
        let name = match name.contains(':') {
            true => name.to_owned(),
            false => format!("minecraft:{name}"),
        };
        if valid_identifier(&name) {
            tidied.insert(key, name);
        }
    }
    if let Some(model @ ("wide" | "slim")) = from.str("model") {
        tidied.insert("model", model);
    }
    tidied
}

fn property(tag: &Tag) -> Option<Tag> {
    let from = tag.as_compound()?;
    let mut property = Compound::new()
        .with("name", from.str("name")?)
        .with("value", from.str("value")?);
    if let Some(signature) = from.str("signature") {
        property.insert("signature", signature);
    }
    Some(property.into())
}

pub(super) static MANNEQUIN: MobType = MobType {
    attributes: &[],
    translation: "entity.minecraft.mannequin",
    max_health: 20.,
    width: 0.6_f32 as f64,
    height: 1.8_f32 as f64,
    eye_height: 1.62_f32 as f64,
    speed: 0.7,
    navigation: &navigation::FARM_GROUND,
    follow_range: 0.,
    panic_speed: 0.,
    tempt_speed: 0.,
    breeding: None,
    hostile: None,
    natural_spawn: None,
    food: None,
    tempt_item: None,
    // As far as anybody sees.
    tracking_range: 512.,
    riding: &Riding {
        rider_offset: |_| 0.6,
        ..Riding::DEFAULT
    },
    fall_damage: true,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &MobSounds {
        ambient: "",
        hurt: "minecraft:entity.generic.hurt",
        death: "minecraft:entity.generic.death",
        step: "",
    },
    hooks: MobHooks {
        lifeless: true,
        dimensions: Some(dimensions),
        scale: Some(|mob| mob.attribute("minecraft:scale", 1.).clamp(0.0625, 16.) as f32),
        sync_every: 2,
        initial_metadata: Some(metadata),
        metadata: Some(changed),
        goal: Some(crate::game::mobs::mannequin::live),
        item_use: Some(ItemUse::Game(crate::game::mobs::mannequin::dress)),
        restless: Some(|mob| bed(mob).is_some() || gliding(mob)),
        soars: Some(soar),
        died: Some(|mob| mob.state[DYING] = 1),
        read_field: Some(read),
        write_fields: Some(write),
        tidy: Some(tidy),
        persistent: Some(|_| true),
        experience: Some(|_, _| 0),
        equipment_pickup: EquipmentPickup::None,
        block_steps: true,
        ..MobHooks::DEFAULT
    },
};
