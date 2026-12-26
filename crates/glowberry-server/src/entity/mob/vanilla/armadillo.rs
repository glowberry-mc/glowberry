//! An armadillo's scute timer, how long it still feels in danger and what
//! its shell is doing all fit in the inline bytes, so it owns no heap.

use super::*;

pub const NAME: &str = "minecraft:armadillo";

/// What clients are sent, by number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Shell {
    Open,
    Rolling,
    Shut,
    Unrolling,
}

impl Shell {
    const ALL: [Self; 4] = [Self::Open, Self::Rolling, Self::Shut, Self::Unrolling];
    const NAMES: [&'static str; 4] = ["idle", "rolling", "scared", "unrolling"];
}

pub fn shell(mob: &Mob) -> Shell {
    Shell::ALL[usize::from(mob.variant & 3)]
}

/// Set beside the shell while it is young.
const YOUNG: u8 = 4;

pub fn set_shell(mob: &mut Mob, shell: Shell) {
    mob.variant = mob.variant & YOUNG | shell as u8;
    mob.goals.0[0] = 0;
    mob.sync.dirty = true;
}

/// Turns its shell has been this way, up to 255.
pub fn elapsed(mob: &Mob) -> u8 {
    mob.goals.0[0]
}

pub fn set_elapsed(mob: &mut Mob, turns: u8) {
    mob.goals.0[0] = turns;
}

/// Turns until it next peeks out.
pub fn peek(mob: &Mob) -> u16 {
    u16::from_le_bytes([mob.goals.0[1], mob.goals.0[2]])
}

pub fn set_peek(mob: &mut Mob, turns: u16) {
    mob.goals.0[1..3].copy_from_slice(&turns.to_le_bytes());
}

/// Whether any players or any undead were about when it last looked round.
pub fn knows(mob: &Mob) -> [bool; 2] {
    [1, 2].map(|kind| mob.goals.0[3] & kind != 0)
}

pub fn set_knows(mob: &mut Mob, [players, undead]: [bool; 2]) {
    mob.goals.0[3] = u8::from(players) | u8::from(undead) << 1;
}

/// The clock `Game::mills_about` keeps.
pub fn pastime(mob: &Mob) -> u8 {
    mob.goals.0[4]
}

pub fn set_pastime(mob: &mut Mob, clock: u8) {
    mob.goals.0[4] = clock;
}

/// Turns until a burn or the like makes it run.
pub fn fright(mob: &Mob) -> u8 {
    mob.voice
}

pub fn set_fright(mob: &mut Mob, turns: u8) {
    mob.voice = turns;
}

/// What a fresh scare sets [`danger`] to.
pub const SCARE: u8 = 81;

/// Turns until it feels safe again. At one it saves as none left.
pub fn danger(mob: &Mob) -> u8 {
    mob.state[4]
}

pub fn set_danger(mob: &mut Mob, turns: u8) {
    mob.state[4] = turns;
}

/// Ticks until it sheds a scute. The young count on below zero. A new one
/// has nothing here until its first turn.
fn scute_timer(mob: &Mob) -> i32 {
    i32::from_le_bytes(std::array::from_fn(|i| mob.state[i]))
}

fn set_scute_timer(mob: &mut Mob, ticks: i32) {
    mob.state[..4].copy_from_slice(&ticks.to_le_bytes());
}

fn shed(mob: &mut Mob, rng: &mut Rng) -> Option<PendingDrop> {
    if mob.no_ai || mob.health <= 0. {
        return None;
    }
    let fresh = |rng: &mut Rng| 6000 + rng.below(6000) as i32;
    let ticks = match scute_timer(mob) {
        0 => fresh(rng),
        ticks => ticks,
    };
    // A save can hold the lowest there is, which vanilla wraps too.
    let ticks = ticks.wrapping_sub(1);
    // It looks before it grows up, so one that just did sheds a tick later.
    let young = mob.variant & YOUNG != 0;
    mob.variant &= !YOUNG;
    if mob.age < 0 {
        mob.variant |= YOUNG;
    }
    let due = ticks <= 0 && mob.age >= 0 && !young;
    // Nought stands for a new one.
    let ticks = if due { fresh(rng) } else { ticks };
    set_scute_timer(mob, if ticks == 0 { -1 } else { ticks });
    due.then_some(&MobDrop {
        table: "minecraft:gameplay/armadillo_shed",
        sound: Some("minecraft:entity.armadillo.scute_drop"),
        ruled: false,
    })
}

pub(super) static ARMADILLO: MobType = MobType {
    attributes: &[TEMPT_RANGE],
    translation: "entity.minecraft.armadillo",
    max_health: 12.,
    width: 0.7_f32 as f64,
    height: 0.65_f32 as f64,
    eye_height: 0.26_f32 as f64,
    speed: 0.14,
    navigation: &navigation::FARM_GROUND,
    follow_range: 16.,
    panic_speed: 2.,
    tempt_speed: 1.25,
    hostile: None,
    natural_spawn: Some(NaturalSpawn::Animal {
        ground_tag: tags::block::ARMADILLO_SPAWNABLE_ON,
    }),
    breeding: Some(Breeding {
        baby_width: 0.42_f32 as f64,
        baby_height: 0.39_f32 as f64,
        baby_eye_height: 0.21875,
        follow_speed: 1.25,
        offspring: |_, _, _, _, _| {},
        eating_sound: Some(|_| "minecraft:entity.armadillo.eat"),
    }),
    food: Some(tags::item::ARMADILLO_FOOD),
    tempt_item: None,
    tracking_range: 160.,
    riding: &Riding::ANIMAL,
    fall_damage: true,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &sounds!("armadillo"),
    hooks: MobHooks {
        // It runs a little after a burn, not because of one.
        panic_ticks: 0,
        braced: Some(|mob, damage| match shell(mob) {
            Shell::Open => damage,
            _ => (damage - 1.).max(0.) / 2.,
        }),
        stung: Some(crate::game::Game::armadillo_stung),
        struck: Some(crate::game::Game::armadillo_struck),
        item_use: Some(ItemUse::Game(crate::game::Game::brush_armadillo)),
        dispensed: Some(crate::game::Game::dispenser_brushes),
        refuses_food: Some(|mob| shell(mob) != Shell::Open),
        sound: Some(|mob, sound| match sound {
            _ if shell(mob) == Shell::Open => mob.ty.sounds.get(sound),
            MobSound::Ambient => "",
            MobSound::Hurt => "minecraft:entity.armadillo.hurt_reduced",
            _ => mob.ty.sounds.get(sound),
        }),
        adjacent_visits: true,
        goal: Some(crate::game::Game::armadillo_goal),
        tick: Some(shed),
        metadata: Some(|mob, values| {
            values.push((18, EntityData::ArmadilloState(shell(mob) as u8)))
        }),
        read_field: Some(read),
        write_fields: Some(|mob, nbt| {
            nbt.insert("state", Shell::NAMES[shell(mob) as usize]);
            // One that never had a turn draws its time when it loads.
            if scute_timer(mob) != 0 {
                nbt.insert("scute_time", scute_timer(mob));
            }
        }),
        write_memories: Some(write_memories),
        ..MobHooks::DEFAULT
    },
};

const DANGER: &str = "minecraft:danger_detected_recently";

fn read(mob: &mut Mob, key: &str, tag: &Tag) -> bool {
    match key {
        "state" => {
            let known = Shell::NAMES
                .iter()
                .position(|&own| Some(own) == tag.as_str());
            mob.variant = known.unwrap_or(0) as u8;
            true
        }
        "scute_time" => {
            let Some(ticks) = tag.as_int() else {
                return false;
            };
            set_scute_timer(mob, if ticks == 0 { -1 } else { ticks });
            true
        }
        "Brain" => {
            let Some(memories) = tag.as_compound().and_then(|b| b.compound("memories")) else {
                return false;
            };
            let left = memories.compound(DANGER).map(|memory| {
                let left = memory.long("ttl").unwrap_or(i64::MAX);
                left.clamp(0, i64::from(SCARE) - 1) as u8 + 1
            });
            set_danger(mob, left.unwrap_or(0));
            memories.iter().all(|(name, _)| name == DANGER)
        }
        _ => false,
    }
}

fn write_memories(mob: &Mob, nbt: &mut Compound) {
    let Some(memories) = nbt
        .compound_mut("Brain")
        .and_then(|brain| brain.compound_mut("memories"))
    else {
        return;
    };
    memories.remove(DANGER);
    if let Some(left) = danger(mob).checked_sub(1) {
        let memory = Compound::new()
            .with("value", true)
            .with("ttl", i64::from(left));
        memories.insert(DANGER, memory);
    }
}
