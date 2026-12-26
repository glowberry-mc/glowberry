//! What pandas and polar bears share. Whom one is after takes a record, which
//! is only there while it has somebody on its mind. The clocks that always run
//! are in the last inline bytes.

use super::*;

/// Why it is after somebody. A later one takes over from an earlier one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cause {
    #[default]
    Hunt,
    Anger,
    /// Somebody else was hit. It goes after them however far off they get.
    Call,
    Guard,
    Blow,
}

impl Cause {
    /// Goal updates before it gives up on somebody it can't see.
    pub fn patience(self) -> u8 {
        if self == Self::Blow { 150 } else { 30 }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Feud {
    /// Who it is after, by network id.
    pub prey: i32,
    pub cause: Cause,
    /// Goal updates since it last saw them, and ticks until its next blow.
    pub unseen: u8,
    pub cooldown: u8,
    /// Ticks until it next growls.
    pub hush: u8,
    /// Who hit it last, by UUID, and for how many more ticks that counts.
    pub foe: u128,
    pub grudge: u8,
    /// Whether it has yet to turn on them for that.
    pub sore: bool,
}

/// Ticks a blow counts for.
pub const GRUDGE: u8 = 100;

pub fn feud(mob: &Mob) -> Option<&Feud> {
    mob.data()
}

/// Its record, made on first use. [`tidy`] lets go of a blank one.
pub fn feud_mut(mob: &mut Mob) -> &mut Feud {
    mob.data.get_or_insert_with(|| Box::<Feud>::default());
    mob.data_mut().expect("a feud")
}

pub fn prey(mob: &Mob) -> i32 {
    feud(mob).map_or(0, |feud| feud.prey)
}

/// Whether it would drop what it is after for `cause`.
pub fn heeds(mob: &Mob, cause: Cause) -> bool {
    feud(mob).is_none_or(|feud| feud.prey == 0 || feud.cause < cause)
}

pub fn turn_on(mob: &mut Mob, prey: i32, cause: Cause) {
    let feud = feud_mut(mob);
    (feud.prey, feud.cause, feud.unseen) = (prey, cause, 0);
}

pub fn give_up(mob: &mut Mob) {
    if let Some(feud) = mob.data_mut::<Feud>() {
        (feud.prey, feud.unseen) = (0, 0);
    }
}

/// Lets go of a record with nobody left in it.
pub fn tidy(mob: &mut Mob) {
    if feud(mob).is_some_and(|feud| feud.prey == 0 && (feud.grudge == 0 || feud.foe == 0)) {
        mob.data = None;
    }
}

/// Takes up a grudge again that a save cut short. The two keys come in any
/// order, and a foe without a time was hit just now. [`tidy`] has to follow.
pub fn read(mob: &mut Mob, key: &str, value: &Tag) -> bool {
    match key {
        "last_hurt_by_mob" => {
            let words = value.as_int_array();
            if let Some(foe) = words.and_then(crate::entity::saved::uuid_from_words) {
                let timed = feud(mob).is_some();
                let feud = feud_mut(mob);
                (feud.foe, feud.sore) = (foe, true);
                if !timed {
                    feud.grudge = GRUDGE;
                }
            }
        }
        "ticks_since_last_hurt_by_mob" => {
            if let Some(ticks) = value.as_int() {
                let left = i32::from(GRUDGE).saturating_sub(ticks);
                feud_mut(mob).grudge = left.clamp(0, GRUDGE.into()) as u8;
            }
        }
        _ => return false,
    }
    true
}

/// Goes on with the fight it was in, given its record from before an edit,
/// unless the edit changed who hit it or when.
pub fn edited(mob: &mut Mob, before: Option<Box<dyn MobData>>) {
    let blow = |mob: &Mob| feud(mob).map_or((0, 0), |feud| (feud.foe, feud.grudge));
    let (foe, grudge) = blow(mob);
    mob.data = before;
    if blow(mob) != (foe, grudge) {
        let feud = feud_mut(mob);
        (feud.foe, feud.grudge, feud.sore) = (foe, grudge, grudge > 0);
    }
    tidy(mob);
}

pub fn write(mob: &Mob, nbt: &mut Compound) {
    if let Some(feud) = feud(mob).filter(|feud| feud.grudge > 0) {
        nbt.insert(
            "last_hurt_by_mob",
            crate::entity::saved::uuid_words(feud.foe),
        );
        nbt.insert(
            "ticks_since_last_hurt_by_mob",
            i32::from(GRUDGE - feud.grudge),
        );
    }
}

/// Set in the byte below while it looks about rather than at a player.
const ABOUT: u8 = 1 << 7;

/// Goal updates left of looking at a player.
pub fn glance(mob: &Mob) -> u8 {
    let left = mob.goals.0[2];
    if left & ABOUT == 0 { left } else { 0 }
}

pub fn set_glance(mob: &mut Mob, updates: u8) {
    mob.goals.0[2] = updates;
}

/// Goal updates left of looking about.
pub fn look_about(mob: &Mob) -> u8 {
    let left = mob.goals.0[2];
    if left & ABOUT == 0 { 0 } else { left & !ABOUT }
}

pub fn set_look_about(mob: &mut Mob, updates: u8) {
    mob.goals.0[2] = if updates == 0 { 0 } else { updates | ABOUT };
}

/// Counts the ticks since it had company. It stops strolling after 100.
pub fn lonely(mob: &mut Mob, company: bool) {
    let ticks = &mut mob.goals.0[3];
    *ticks = if company { 0 } else { ticks.saturating_add(1) };
}

pub fn strolls(mob: &Mob) -> bool {
    mob.goals.0[3] < 100
}

/// Ticks until it next thinks of going for its foe.
pub fn patience(mob: &Mob) -> u8 {
    mob.goals.0[4]
}

pub fn set_patience(mob: &mut Mob, ticks: u8) {
    mob.goals.0[4] = ticks;
}
