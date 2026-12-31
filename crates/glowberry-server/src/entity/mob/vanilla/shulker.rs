//! The first three bytes are the saved face, peek and colour. The other two
//! hold the actual opening and the time left to watch or shoot.
use super::*;
use crate::block::{DirectionExt, table_sin};
use crate::entity::attributes::{self, Change};
use glowberry_data::property::Direction;
use glowberry_protocol::packets::play::AttributeModifier;
use hostile::{Despawn, Hostile, PlayerTargeting};

pub const NAME: &str = "minecraft:shulker";
pub const FACES: [Direction; 6] = [
    Direction::Down,
    Direction::Up,
    Direction::North,
    Direction::South,
    Direction::West,
    Direction::East,
];

// The spare bits of the face remember which default bases vanilla has saved.
const FACE: u8 = 7;
const SPEED: u8 = 8;
const ARMOUR: u8 = 16;
/// A fresh summon only gets its armour the first time it shuts itself.
const ARMOURED: u8 = 32;
const COVERED: &str = "minecraft:covered";
const COVER: f64 = 20.;

pub fn side(mob: &Mob) -> u8 {
    mob.state[0] & FACE
}

pub fn attach(mob: &mut Mob, next: u8) {
    mob.sync.dirty |= side(mob) != next;
    mob.state[0] = (mob.state[0] & !FACE) | next;
}

pub fn face(mob: &Mob) -> Direction {
    FACES[usize::from(side(mob))]
}

fn read_attributes(mob: &mut Mob, attributes: &mut Tag) {
    let Tag::List(entries) = attributes else {
        return;
    };
    let mut entries_vec = std::mem::take(entries).into_vec();
    entries_vec.retain_mut(|tag| {
        let Some(attr) = tag.as_compound_mut() else {
            return true;
        };
        let (flag, base) = match attr.str("id") {
            Some("minecraft:movement_speed") => (SPEED, 0.7),
            Some("minecraft:armor") => {
                if let Some(Tag::List(modifiers)) = attr.get_mut("modifiers") {
                    let mut kept = std::mem::take(modifiers).into_vec();
                    kept.retain(|m| {
                        // One a command made with other figures stays as it is.
                        let covered = m.as_compound().is_some_and(|m| {
                            m.str("id") == Some(COVERED)
                                && m.double("amount") == Some(COVER)
                                && m.str("operation") == Some("add_value")
                        });
                        if covered {
                            mob.state[0] |= ARMOURED;
                        }
                        !covered
                    });
                    if kept.is_empty() {
                        attr.remove("modifiers");
                    } else {
                        *modifiers = kept.into_boxed_slice();
                    }
                }
                (ARMOUR, 0.)
            }
            _ => return true,
        };
        mob.state[0] |= flag;
        attr.len() != 2 || attr.double("base") != Some(base)
    });
    *entries = entries_vec.into_boxed_slice();
}

fn write_attributes(mob: &Mob, nbt: &mut Compound) {
    for (flag, id, base) in [
        (SPEED, "minecraft:movement_speed", 0.7),
        (ARMOUR, "minecraft:armor", 0.),
    ] {
        if mob.state[0] & flag != 0
            && attributes::entry(Some(nbt), id).is_none()
            && let Some(Tag::List(list)) = nbt.get_mut("attributes")
        {
            let mut entries = std::mem::take(list).into_vec();
            entries.push(Tag::compound(
                Compound::new().with("id", id).with("base", base),
            ));
            *list = entries.into_boxed_slice();
        }
    }
    if mob.state[0] & ARMOURED != 0 {
        attributes::change(
            nbt,
            "minecraft:armor",
            0.,
            Change::Add(AttributeModifier {
                id: COVERED,
                amount: COVER,
                operation: 0,
            }),
        );
    }
}

pub fn peek(mob: &mut Mob, level: u8) {
    let armour = attributes::entry(mob.extra.as_deref(), "minecraft:armor");
    if attributes::modifiers(armour).any(|modifier| modifier.id == COVERED) {
        mob.change_attribute("minecraft:armor", Change::Remove(COVERED));
    }
    mob.state[0] = (mob.state[0] & !ARMOURED) | ARMOUR | if level == 0 { ARMOURED } else { 0 };
    mob.state[1] = level;
    mob.sync.dirty = true;
}

pub fn opening(mob: &Mob) -> f64 {
    // The shell rounds to the nearest step in the sine table.
    let progress = f64::from(mob.state[3]) / 100.;
    let phase = (progress + 0.5) * std::f64::consts::PI + std::f64::consts::PI / 65536.;
    f64::from(0.5 - table_sin(phase) * 0.5)
}

pub fn animate(mob: &mut Mob) -> f64 {
    if !mob.no_ai {
        mob.state[0] |= SPEED;
    }
    let now = mob.state[3];
    let wanted = (mob.state[1] as i8).clamp(0, 100) as u8;
    if now == wanted {
        return 0.;
    }
    let old = opening(mob);
    mob.state[3] = wanted.clamp(now.saturating_sub(5), now + 5);
    opening(mob) - old
}

pub fn bounds(mob: &Mob) -> Aabb {
    let [x, y, z] = mob.pos;
    let slide = face(mob).opposite().step();
    let extension = opening(mob);
    let min = [x - 0.5, y, z - 0.5];
    Aabb {
        min: std::array::from_fn(|i| min[i] + extension * f64::from(slide[i].min(0))),
        max: std::array::from_fn(|i| min[i] + 1. + extension * f64::from(slide[i].max(0))),
    }
}

pub fn snap([x, y, z]: [f64; 3]) -> [f64; 3] {
    [x.floor() + 0.5, (y + 0.5).floor(), z.floor() + 0.5]
}

pub(super) static SHULKER: MobType = MobType {
    attributes: &[],
    riding: &Riding::DEFAULT,
    translation: "entity.minecraft.shulker",
    max_health: 30.,
    width: 1.,
    height: 1.,
    eye_height: 0.5,
    speed: 0.7,
    navigation: &navigation::HEAVY_GROUND,
    follow_range: 16.,
    panic_speed: 0.,
    tempt_speed: 0.,
    breeding: None,
    hostile: Some(Hostile {
        targeting: PlayerTargeting {
            search_interval: 0,
            unseen_updates: 0,
            min_range: 0.,
        },
        despawn: Despawn {
            in_peaceful: false,
            near: Despawn::MONSTER.near,
            far: f64::INFINITY,
        },
        melee: None,
        ranged: None,
        burns_in_daylight: false,
        baby: None,
        armour: 0.,
        experience: 5,
    }),
    natural_spawn: None,
    food: None,
    tempt_item: None,
    tracking_range: 160.,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0, 0, 16, 0, 0],
    sounds: &MobSounds {
        ambient: "minecraft:entity.shulker.ambient",
        hurt: "minecraft:entity.shulker.hurt",
        death: "minecraft:entity.shulker.death",
        noises: |_| &Noises {
            swim: "",
            splash: Noises::NEUTRAL.splash,
            ..Noises::HOSTILE
        },
        ..MobSounds::SILENT
    },
    hooks: MobHooks {
        monster_rules: MonsterRules::Exempt,
        anchored: Some(&Anchor {
            bounds,
            snap,
            read_attributes,
            write_attributes,
        }),
        item_components: &[MobComponent(
            "minecraft:shulker/color",
            "Color",
            |mob| i32::from(mob.state[2]),
            |mob, value| mob.state[2] = value as u8 & 15,
        )],
        holds_station: true,
        fire_immune: true,
        pushable: false,
        pushes: false,
        launch: Some(|_, _, _| true),
        immune: Some(|mob, _, arrow| arrow && mob.state[1] == 0),
        ballast: Some(|mob| {
            (mob.state[0] & ARMOURED != 0).then_some(Ballast {
                buoyant: false,
                modifiers: &[glowberry_data::archetypes::AttributeModifier {
                    attribute: "minecraft:armor",
                    id: COVERED,
                    amount: COVER,
                    operation: 0,
                }],
            })
        }),
        loot_table: Some("minecraft:entities/shulker"),
        sound: Some(|mob, action| match action {
            MobSound::Hurt if mob.state[1] == 0 => "minecraft:entity.shulker.hurt_closed",
            MobSound::Ambient if mob.state[1] == 0 => "",
            _ => mob.ty.sounds.get(action),
        }),
        comfort: Some(Comfort::Anywhere),
        metadata: Some(|mob, values| {
            values.push((16, EntityData::Direction(face(mob))));
            values.push((17, EntityData::Byte(mob.state[1])));
            values.push((18, EntityData::Byte(mob.state[2])));
        }),
        read_field: Some(|mob, key, value| {
            let byte = value.as_byte().unwrap_or_default();
            match key {
                "AttachFace" => mob.state[0] = byte.unsigned_abs() % 6,
                "Peek" => mob.state[1] = byte as u8,
                "Color" => mob.state[2] = byte as u8,
                _ => return false,
            }
            true
        }),
        write_fields: Some(|mob, nbt| {
            nbt.insert("AttachFace", side(mob) as i8);
            nbt.insert("Peek", mob.state[1] as i8);
            nbt.insert("Color", mob.state[2] as i8);
        }),
        goal: Some(crate::game::mobs::shulker::watch),
        after_move: Some(crate::game::mobs::shulker::settle),
        suffer: Some(crate::game::Game::hurt_shell),
        ..MobHooks::DEFAULT
    },
};
