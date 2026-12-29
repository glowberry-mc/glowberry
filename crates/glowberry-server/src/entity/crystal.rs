//! A stationary End crystal. The beam and base are independent of the
//! bedrock block under a generated spike crystal.

use glowberry_protocol::packets::block::BlockPos;

use super::saved::SavedFields;

pub const NAME: &str = "minecraft:end_crystal";

#[derive(Clone)]
pub struct Crystal {
    pub id: i32,
    pub uuid: u128,
    pub pos: [f64; 3],
    pub velocity: [f64; 3],
    pub rotation: [f32; 2],
    pub on_ground: bool,
    pub beam: Option<BlockPos>,
    pub base: bool,
    pub removed: bool,
    pub sent_velocity: Option<[f32; 3]>,
    pub saved: SavedFields,
}

impl Crystal {
    /// An explosion removes nearby crystals without setting off another blast.
    pub fn destroy(&mut self, creative: bool) -> bool {
        if self.removed || (!creative && self.saved.invulnerable()) {
            return false;
        }
        self.removed = true;
        true
    }
}
