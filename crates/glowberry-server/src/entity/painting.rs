//! The network anchor is an air cell. Tracking and saving use the canvas centre.
use super::saved::SavedFields;
use crate::block::DirectionExt;
use glowberry_data::{Aabb, SyncedRegistry, painting_sizes, property::Direction};
use glowberry_protocol::packets::block::BlockPos;

pub const NAME: &str = "minecraft:painting";
pub const FACES: [Direction; 4] = [
    Direction::South,
    Direction::West,
    Direction::North,
    Direction::East,
];

pub fn variants() -> &'static SyncedRegistry {
    SyncedRegistry::get("minecraft:painting_variant").unwrap()
}

#[derive(Clone, Copy)]
pub struct Variant {
    pub id: u16,
    pub size: [u8; 2],
}

impl Variant {
    pub fn get(id: u16) -> Option<Self> {
        Some(Self {
            id,
            size: *painting_sizes().get(usize::from(id))?,
        })
    }

    /// The one that takes the place of any there is no knowing.
    pub fn first() -> Self {
        Self::get(0).expect("a registry with paintings")
    }

    pub fn named(name: &str) -> Option<Self> {
        let id = match name.contains(':') {
            true => variants().id_of(name),
            false => variants().id_of(&format!("minecraft:{name}")),
        }?;
        Self::get(id.try_into().ok()?)
    }
}

#[derive(Clone)]
pub struct Painting {
    pub id: i32,
    pub uuid: u128,
    pub anchor: BlockPos,
    pub face: Direction,
    pub variant: Variant,
    pub support_ticks: u8,
    pub on_ground: bool,
    pub rotation: [f32; 2],
    /// Saved after a pull, without moving the anchor.
    pub velocity: [f64; 3],
    pub removed: bool,
    pub saved: SavedFields,
}

impl Painting {
    pub fn facing(&self) -> u8 {
        FACES.iter().position(|&f| f == self.face).unwrap() as u8
    }

    pub fn position(&self) -> [f64; 3] {
        let [width, height] = self.variant.size;
        let p = self.anchor;
        let [x, _, z] = self.face.step().map(f64::from);
        // Even spans have an extra cell above and to the viewer's right.
        let shift = if width.is_multiple_of(2) { 0.5 } else { 0. };
        [
            f64::from(p.x) + 0.5 - x * 0.46875 + z * shift,
            f64::from(p.y) + if height.is_multiple_of(2) { 1. } else { 0.5 },
            f64::from(p.z) + 0.5 - z * 0.46875 - x * shift,
        ]
    }

    pub fn bounds(&self) -> Aabb {
        let pos = self.position();
        let [width, height] = self.variant.size.map(f64::from);
        let mut half = self
            .face
            .step()
            .map(|n| if n == 0 { width / 2. } else { 0.03125 });
        half[1] = height / 2.;
        Aabb {
            min: std::array::from_fn(|i| pos[i] - half[i]),
            max: std::array::from_fn(|i| pos[i] + half[i]),
        }
    }
}
