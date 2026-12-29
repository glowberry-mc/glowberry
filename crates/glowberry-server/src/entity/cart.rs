//! Minecarts share one pool. Only a cart with contents or an open menu needs slots.
use glowberry_data::Aabb;
use glowberry_nbt::Compound;
use glowberry_protocol::packets::play::CartStep;

use super::{
    current::Soaked,
    riding::{Cargo, MotionSync, Stride},
};
use crate::block_entity::StorageKind;

mod travel;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Rideable,
    Chest,
    Hopper,
    Furnace,
    Tnt,
    Spawner,
    Command,
}

pub const KINDS: [Kind; 7] = [
    Kind::Rideable,
    Kind::Chest,
    Kind::Hopper,
    Kind::Furnace,
    Kind::Tnt,
    Kind::Spawner,
    Kind::Command,
];

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Rideable => "minecraft:minecart",
            Self::Chest => "minecraft:chest_minecart",
            Self::Hopper => "minecraft:hopper_minecart",
            Self::Furnace => "minecraft:furnace_minecart",
            Self::Tnt => "minecraft:tnt_minecart",
            Self::Spawner => "minecraft:spawner_minecart",
            Self::Command => "minecraft:command_block_minecart",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        KINDS.into_iter().find(|kind| kind.name() == id)
    }

    pub fn drop_name(self) -> &'static str {
        match self {
            Self::Spawner | Self::Command => Self::Rideable.name(),
            _ => self.name(),
        }
    }

    pub fn storage(self) -> Option<StorageKind> {
        match self {
            Self::Chest => Some(StorageKind::Chest),
            Self::Hopper => Some(StorageKind::Hopper),
            _ => None,
        }
    }
}

#[derive(Clone)]
pub struct Cart {
    pub id: i32,
    pub uuid: u128,
    pub kind: Kind,
    pub pos: [f64; 3],
    pub velocity: [f64; 3],
    pub rotation: [f32; 2],
    pub snare: super::physics::Snare,
    pub fall: f64,
    pub on_ground: bool,
    pub removed: bool,
    pub vehicle: i32,
    pub cargo: Cargo,
    pub enabled: bool,
    pub fuel: i16,
    pub push: [f64; 3],
    pub fuse: i32,
    pub hurt: f32,
    pub hurt_ticks: u8,
    pub hurt_reversed: bool,
    pub command_delay: u8,
    pub flipped: bool,
    pub first: bool,
    pub soaked: Soaked,
    pub stride: Stride,
    pub age: u32,
    pub sync: MotionSync,
    pub steps: Vec<CartStep>,
}

/// The ticks between a cart's commands, and before the first.
pub const COMMAND_DELAY: u8 = 4;

impl Cart {
    pub fn new(kind: Kind, uuid: u128, pos: [f64; 3]) -> Self {
        Self {
            id: 0,
            uuid,
            kind,
            pos,
            velocity: [0.; 3],
            rotation: [0.; 2],
            snare: Default::default(),
            fall: 0.,
            on_ground: false,
            removed: false,
            vehicle: 0,
            cargo: Cargo::new(kind.storage()),
            steps: Vec::new(),
            enabled: true,
            fuel: 0,
            push: [0.; 3],
            fuse: -1,
            hurt: 0.,
            hurt_ticks: 0,
            hurt_reversed: false,
            command_delay: COMMAND_DELAY,
            flipped: false,
            first: true,
            // One set down in water makes no splash, but one that comes from a
            // save or a command does.
            soaked: Soaked::WET,
            stride: Stride::default(),
            age: 0,
            sync: MotionSync {
                base: pos,
                ..MotionSync::default()
            },
        }
    }

    pub fn data(&self) -> Option<&Compound> {
        self.cargo.data()
    }

    pub fn data_mut(&mut self) -> &mut Compound {
        self.cargo.data_mut()
    }

    pub fn bounds(&self) -> Aabb {
        let [x, y, z] = self.pos;
        let half = f64::from(0.49_f32);
        Aabb {
            min: [x - half, y, z - half],
            max: [x + half, y + f64::from(0.7_f32), z + half],
        }
    }

    pub fn signal(&self) -> u8 {
        if self.kind == Kind::Command {
            self.data()
                .and_then(|n| n.int("SuccessCount"))
                .unwrap_or_default()
                .clamp(0, 15) as u8
        } else {
            self.cargo
                .items
                .as_deref()
                .map_or(0, crate::block::inventory_signal)
        }
    }
}
