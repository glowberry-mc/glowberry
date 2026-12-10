//! Default food components from the item reports.

use crate::ItemId;

type EffectGroup = (f32, &'static [(&'static str, i32, u8)]);

pub struct Food {
    pub nutrition: i32,
    pub saturation: f32,
    pub always: bool,
    pub ticks: u16,
    pub sound: Option<&'static str>,
    pub remainder: Option<&'static str>,
    pub effects: &'static [EffectGroup],
}

pub fn get(item: ItemId) -> Option<&'static Food> {
    let index = FOOD.binary_search_by_key(&item.0, |entry| entry.0).ok()?;
    Some(&FOOD[index].1)
}

include!(concat!(env!("OUT_DIR"), "/food.rs"));
