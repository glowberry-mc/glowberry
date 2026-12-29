//! Experience orb state, shared by the simulation and entity chunk IO.

pub const UPDATE_INTERVAL: u8 = 20;

use super::saved::SavedFields;

#[derive(Clone)]
pub struct Orb {
    pub id: i32,
    pub uuid: u128,
    pub pos: [f64; 3],
    pub velocity: [f64; 3],
    pub rotation: [f32; 2],
    pub points: i32,
    pub count: i32,
    pub age: i16,
    pub ticks: u16,
    pub target: Option<i32>,
    pub on_ground: bool,
    pub snare: super::physics::Snare,
    pub fall: f64,
    pub saved: SavedFields,
}
