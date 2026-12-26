//! A frame is anchored in the air cell in front of the support.
use super::saved::SavedFields;
use crate::block::DirectionExt;
use glowberry_data::{Aabb, property::Direction};
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

#[derive(Clone)]
pub struct Frame {
    pub id: i32,
    pub uuid: u128,
    pub anchor: BlockPos,
    pub face: Direction,
    pub glow: bool,
    pub item: ItemStack,
    pub turn: i8,
    pub support_ticks: u8,
    pub on_ground: bool,
    pub rotation: [f32; 2],
    /// Saved after a pull, without moving the anchor.
    pub velocity: [f64; 3],
    pub chance: f32,
    pub fixed: bool,
    pub invisible: bool,
    pub removed: bool,
    pub saved: SavedFields,
}

impl Frame {
    pub fn name(&self) -> &'static str {
        if self.glow {
            "minecraft:glow_item_frame"
        } else {
            "minecraft:item_frame"
        }
    }

    /// How far round its item has been turned, for a comparator.
    pub fn signal(&self) -> u8 {
        if self.item.is_empty() {
            0
        } else {
            (self.turn + 1).max(0) as u8
        }
    }

    pub fn position(&self) -> [f64; 3] {
        let p = self.anchor;
        let normal = self.face.step();
        let block = [p.x, p.y, p.z];
        std::array::from_fn(|i| f64::from(block[i]) + 0.5 - f64::from(normal[i]) * 0.46875)
    }

    pub fn aligned(face: Direction) -> [f32; 2] {
        match face {
            Direction::North => [180., 0.],
            Direction::East => [270., 0.],
            Direction::South => [0., 0.],
            Direction::West => [90., 0.],
            Direction::Up => [0., -90.],
            Direction::Down => [0., 90.],
        }
    }

    pub fn bounds(&self) -> Aabb {
        let half = self
            .face
            .step()
            .map(|step| if step == 0 { 0.375 } else { 0.03125 });
        let pos = self.position();
        Aabb {
            min: std::array::from_fn(|i| pos[i] - half[i]),
            max: std::array::from_fn(|i| pos[i] + half[i]),
        }
    }
}
