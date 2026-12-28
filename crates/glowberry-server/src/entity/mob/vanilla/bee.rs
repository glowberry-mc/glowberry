//! A flying worker uses the usual navigation state. Only bees with a hive
//! or a remembered flower allocate the two packed positions.

pub(super) mod flight;

use super::*;
use glowberry_anvil::Difficulty;
use glowberry_protocol::packets::play::ENTITY_NO_GRAVITY;

pub const NAME: &str = "minecraft:bee";
pub const NECTAR: u8 = 8;
pub const STUNG: u8 = 4;
pub const ROLLING: u8 = 2;
const HOME: u8 = 16;
const FLOWER: u8 = 32;
/// The stages of an angry bee's attack, one at a time. The bee takes its
/// target on a tick that can't start the attack, waits for a check, then
/// attacks. Clients are never sent these bits and they are never saved.
pub const ATTACK_TAKEN: u8 = 64;
pub const ATTACK_WAITING: u8 = 128;
pub const ATTACKING: u8 = 1;
pub const ATTACK: u8 = ATTACK_TAKEN | ATTACK_WAITING | ATTACKING;

pub(super) static BEE: MobType = MobType {
    attributes: &[
        (Attribute::AttackDamage, 2.),
        TEMPT_RANGE,
        (Attribute::FlyingSpeed, 0.6_f32 as f64),
    ],
    translation: "entity.minecraft.bee",
    max_health: 10.0,
    width: 0.55_f32 as f64,
    height: 0.5,
    eye_height: 0.3_f32 as f64,
    speed: 0.3_f32 as f64,
    navigation: &flight::Air,
    follow_range: 16.0,
    panic_speed: 0.0,
    tempt_speed: 1.25,
    breeding: Some(Breeding {
        baby_width: 0.275_f32 as f64,
        baby_height: 0.25,
        baby_eye_height: 0.15_f32 as f64,
        follow_speed: 1.0,
        offspring: inherit_appearance,
        eating_sound: None,
    }),
    hostile: None,
    natural_spawn: None,
    food: Some(tags::item::BEE_FOOD),
    tempt_item: None,
    tracking_range: 160.0,
    riding: &Riding::ANIMAL,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &MobSounds {
        ambient: "",
        hurt: "minecraft:entity.bee.hurt",
        death: "minecraft:entity.bee.death",
        ..MobSounds::SILENT
    },
    hooks: MobHooks {
        alights: true,
        item_use: Some(ItemUse::Game(crate::game::Game::offer_bee_rose)),
        comfort: Some(Comfort::Anywhere),
        neutral: Some(NeutralAnger {
            on_clear: Some(|mob| {
                set(mob, ROLLING, false);
                set_attack(mob, 0);
            }),
            on_hit: Some(crate::game::Game::bee_hurt_by),
            on_activate: Some(crate::game::Game::bee_anger_activated),
            alert_pack: Some(crate::game::Game::alert_bees),
            sync_metadata: true,
            keeps_route: true,
            ..NeutralAnger::DEFAULT
        }),
        flight: Some(FlightGoal::Pollinate),
        wingbeat: Some(Wingbeat::Timed(|mob| mob.ticks.is_multiple_of(2))),
        melee_kind: DamageKind::Sting,
        metadata: Some(|mob, values| {
            // It falls until its first flight, which its viewers have to hear of.
            if mob.flags.no_gravity() && !values.iter().any(|(id, _)| *id == ENTITY_NO_GRAVITY) {
                values.push((ENTITY_NO_GRAVITY, EntityData::Bool(true)));
            }
            values.push((
                18,
                EntityData::Byte(mob.state[0] & (NECTAR | STUNG | ROLLING)),
            ));
            values.push((19, EntityData::VarLong(anger(mob).map_or(-1, |a| a.until))));
        }),
        read_field: Some(read),
        write_fields: Some(write),
        hit_effect: Some(|_, difficulty, _| match difficulty {
            Difficulty::Normal => Some(("minecraft:poison", 200)),
            Difficulty::Hard => Some(("minecraft:poison", 360)),
            _ => None,
        }),
        ..MobHooks::DEFAULT
    },
};

pub fn has(mob: &Mob, mask: u8) -> bool {
    mob.state[0] & mask != 0
}

pub fn set(mob: &mut Mob, mask: u8, value: bool) {
    mob.sync.dirty |= has(mob, mask) != value;
    mob.state[0] = (mob.state[0] & !mask) | if value { mask } else { 0 };
}

/// Moves a bee's attack to one of the `ATTACK` stages, or ends it with 0.
pub fn set_attack(mob: &mut Mob, stage: u8) {
    mob.state[0] = mob.state[0] & !ATTACK | stage;
}

#[derive(Clone, Default)]
struct Places {
    hive: i64,
    flower: i64,
}

fn places(mob: &mut Mob) -> &mut Places {
    mob.data.get_or_insert_with(|| Box::<Places>::default());
    mob.data_mut().expect("bee memory")
}

pub fn home(mob: &Mob) -> Option<BlockPos> {
    let places = mob.data::<Places>()?;
    has(mob, HOME).then(|| BlockPos::from_packed(places.hive))
}

pub fn set_home(mob: &mut Mob, pos: Option<BlockPos>) {
    set(mob, HOME, pos.is_some());
    if let Some(pos) = pos {
        places(mob).hive = pos.packed();
    } else if !has(mob, FLOWER) {
        mob.data = None;
    }
}

pub fn flower(mob: &Mob) -> Option<BlockPos> {
    let places = mob.data::<Places>()?;
    has(mob, FLOWER).then(|| BlockPos::from_packed(places.flower))
}

pub fn set_flower(mob: &mut Mob, pos: Option<BlockPos>) {
    set(mob, FLOWER, pos.is_some());
    if let Some(pos) = pos {
        places(mob).flower = pos.packed();
    } else if !has(mob, HOME) {
        mob.data = None;
    }
}

/// During a flower visit, progress includes the approach and hovering only
/// counts ticks close to the flower. After a sting only progress matters.
/// Breeding uses the other half of the shared goal memory.
#[derive(Default)]
pub struct Flight {
    pub elapsed: u16,
    pub crops: u8,
    pub search_delay: u8,
    pub progress: u16,
    pub excluded: u16,
    pub hovering: u16,
}

impl Flight {
    pub fn of(mob: &Mob) -> Self {
        let [_, lo, hi, crops, search_delay] = mob.state;
        // Two 12-bit clocks share three bytes. A visit lasts up to 600
        // ticks and a stung bee survives at most another 1,200.
        let [a, b, c, d, e] = mob.goals.0;
        let clocks = u32::from_le_bytes([a, b, c, 0]);
        Self {
            elapsed: u16::from_ne_bytes([lo, hi]),
            crops,
            search_delay,
            progress: (clocks & 0xfff) as u16,
            hovering: (clocks >> 12) as u16,
            excluded: u16::from_ne_bytes([d, e]),
        }
    }

    pub fn store(self, mob: &mut Mob) {
        let [lo, hi] = self.elapsed.to_ne_bytes();
        mob.state = [mob.state[0], lo, hi, self.crops, self.search_delay];
        assert!(self.progress < 4096 && self.hovering < 4096);
        let clocks = u32::from(self.progress) | (u32::from(self.hovering) << 12);
        let [a, b, c, _] = clocks.to_le_bytes();
        let [d, e] = self.excluded.to_ne_bytes();
        mob.goals.0 = [a, b, c, d, e];
    }
}

pub fn position(tag: &Tag) -> Option<BlockPos> {
    let &[x, y, z] = tag.as_int_array()? else {
        return None;
    };
    Some(BlockPos::new(x, y, z))
}

pub fn coordinates(pos: BlockPos) -> Tag {
    Tag::int_array([pos.x, pos.y, pos.z])
}

fn read(mob: &mut Mob, key: &str, value: &Tag) -> bool {
    let mut flight = Flight::of(mob);
    let count = || value.as_int().unwrap_or(0).clamp(0, i32::from(u16::MAX)) as u16;
    match key {
        "HasNectar" => set(mob, NECTAR, value.as_bool() == Some(true)),
        "HasStung" => set(mob, STUNG, value.as_bool() == Some(true)),
        "TicksSincePollination" => flight.elapsed = count(),
        "CannotEnterHiveTicks" => flight.excluded = count(),
        "CropsGrownSincePollination" => flight.crops = count().min(255) as u8,
        "hive_pos" => set_home(mob, position(value)),
        "flower_pos" => set_flower(mob, position(value)),
        "anger_end_time" => return *value == Tag::Long(-1),
        _ => return false,
    }
    flight.store(mob);
    true
}

fn write(mob: &Mob, nbt: &mut Compound) {
    let flight = Flight::of(mob);
    nbt.insert("HasNectar", has(mob, NECTAR));
    nbt.insert("HasStung", has(mob, STUNG));
    nbt.insert("TicksSincePollination", i32::from(flight.elapsed));
    nbt.insert("CannotEnterHiveTicks", i32::from(flight.excluded));
    nbt.insert("CropsGrownSincePollination", i32::from(flight.crops));
    nbt.insert("anger_end_time", -1_i64);
    if let Some(pos) = home(mob) {
        nbt.insert("hive_pos", coordinates(pos));
    }
    if let Some(pos) = flower(mob) {
        nbt.insert("flower_pos", coordinates(pos));
    }
}
