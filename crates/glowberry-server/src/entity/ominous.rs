//! The item an ominous trial holds in the air before letting it go.

use glowberry_protocol::item::ItemStack;

use super::saved::SavedFields;

pub const NAME: &str = "minecraft:ominous_item_spawner";

#[derive(Clone)]
pub struct OminousItem {
    pub id: i32,
    pub uuid: u128,
    pub pos: [f64; 3],
    pub rotation: [f32; 2],
    pub stack: ItemStack,
    /// Vanilla saves the whole wait and not the time already spent, so a
    /// reload starts it again.
    pub delay: i64,
    pub age: i64,
    pub removed: bool,
    pub on_ground: bool,
    pub sync: super::StationarySync,
    pub saved: SavedFields,
}

impl OminousItem {
    pub fn new(uuid: u128, pos: [f64; 3], stack: ItemStack, delay: i64) -> Self {
        Self {
            id: 0,
            uuid,
            pos,
            rotation: [0.; 2],
            stack,
            delay,
            age: 0,
            removed: false,
            on_ground: false,
            sync: Default::default(),
            saved: SavedFields::default(),
        }
    }

    pub fn now(&self) -> super::Shown {
        super::Shown {
            pos: self.pos,
            yaw: self.rotation[0],
            pitch: self.rotation[1],
            on_ground: self.on_ground,
        }
    }
}
