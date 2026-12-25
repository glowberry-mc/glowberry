//! A cushion lies on whatever is under it, at any height. It never moves by
//! itself, and only looks at the blocks around it now and then.
use super::saved::SavedFields;
use glowberry_data::{Aabb, BlockId, ItemId};
use glowberry_protocol::{item::dye_name, packets::block::BlockPos};

pub const NAME: &str = "minecraft:cushion";
pub const HEIGHT: f64 = 0.25;

#[derive(Clone)]
pub struct Cushion {
    pub id: i32,
    pub uuid: u128,
    pub pos: [f64; 3],
    /// Saved, and otherwise unused: it can differ from where the cushion is.
    pub block: BlockPos,
    pub rotation: [f32; 2],
    /// Only kept for the save.
    pub velocity: [f64; 3],
    /// Its dye's number, which is white if a save has it wrong.
    pub colour: u8,
    pub on_ground: bool,
    pub removed: bool,
    pub support_ticks: u8,
    pub vehicle: i32,
    pub saved: SavedFields,
}

impl Cushion {
    pub fn move_to(&mut self, pos: [f64; 3]) {
        self.pos = pos;
        self.block = super::mob::block_at(pos);
    }

    pub fn bounds(&self) -> Aabb {
        bounds(self.pos)
    }

    pub fn colour_name(&self) -> &'static str {
        dye_name(self.colour).expect("one of sixteen dyes")
    }

    /// What it drops.
    pub fn item(&self) -> ItemId {
        let name = format!("minecraft:{}_cushion", self.colour_name());
        ItemId::from_name(&name).expect("a cushion for every dye")
    }

    /// What it sheds as it breaks.
    pub fn wool(&self) -> BlockId {
        let name = format!("minecraft:{}_wool", self.colour_name());
        BlockId::from_name(&name).expect("wool for every dye")
    }
}

pub fn bounds([x, y, z]: [f64; 3]) -> Aabb {
    Aabb {
        min: [x - 0.5, y, z - 0.5],
        max: [x + 0.5, y + HEIGHT, z + 0.5],
    }
}
