//! Independent item components used when eating or drinking.

use crate::ItemId;

#[derive(Clone, Copy)]
pub struct Food {
    pub nutrition: i32,
    pub saturation: f32,
    pub always: bool,
}

pub enum Action {
    Apply(f32, &'static [(&'static str, i32, u8)]),
    Clear,
    Remove(&'static str),
    Teleport(f32, bool),
    Sound(&'static str),
}

pub struct Consumable {
    pub food: Option<Food>,
    pub ticks: u16,
    pub drink: bool,
    pub sound: Option<&'static str>,
    pub remainder: Option<&'static str>,
    pub omen: Option<u8>,
    pub effects: &'static [Action],
}

pub fn get(item: ItemId) -> Option<&'static Consumable> {
    let index = CONSUMABLES
        .binary_search_by_key(&item.0, |entry| entry.0)
        .ok()?;
    Some(&CONSUMABLES[index].1)
}

pub fn cooldown(item: ItemId) -> (u16, Option<&'static str>) {
    COOLDOWNS
        .iter()
        .find(|entry| entry.0 == item.0)
        .map_or((0, None), |&(_, ticks, group)| (ticks, group))
}

include!(concat!(env!("OUT_DIR"), "/food.rs"));
