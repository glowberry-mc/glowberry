//! What an End gateway remembers: how long it has stood, where it leads and
//! how soon it works again. `game/gateways.rs` takes travellers through.

use std::sync::atomic::{AtomicI64, Ordering::Relaxed};

use glowberry_data::Aabb;
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;

use super::{World, chunk::ChunkPos};
use crate::block_entity::{BlockEntityData, LocalPos, TickScratch};

pub(crate) const ID: &str = "minecraft:end_gateway";
/// Ticks a gateway rests once something has touched it.
const REST: u16 = 40;
/// An old gateway also rests each time its age reaches a multiple of this.
const PULSE: i64 = 2400;

/// Both clocks run without marking the chunk for saving.
#[derive(Debug, Default)]
pub struct Gateway {
    age: AtomicI64,
    pub(crate) rest: TickScratch,
    pub exit: Option<BlockPos>,
    /// Whether travellers land at the exit itself and not on ground near it.
    pub exact: bool,
    extra: Option<Box<Compound>>,
}

impl Clone for Gateway {
    fn clone(&self) -> Self {
        Self {
            age: AtomicI64::new(self.age.load(Relaxed)),
            rest: self.rest.clone(),
            exit: self.exit,
            exact: self.exact,
            extra: self.extra.clone(),
        }
    }
}

impl Gateway {
    pub fn extra(&self) -> Option<&Compound> {
        self.extra.as_deref()
    }

    pub fn load(mut data: Compound) -> Self {
        // Nothing beyond this can be loaded.
        let near = |at: &[i32]| at.iter().all(|n| n.unsigned_abs() < 30_000_000);
        let exit = match data.int_array("exit_portal") {
            Some(&[x, y, z]) if near(&[x, y, z]) => Some(BlockPos::new(x, y, z)),
            _ => None,
        };
        let age = data.long("Age").unwrap_or_default();
        let exact = data.byte("ExactTeleport").is_some_and(|on| on != 0);
        for key in [
            "id",
            "x",
            "y",
            "z",
            "keepPacked",
            "Age",
            "exit_portal",
            "ExactTeleport",
        ] {
            data.remove(key);
        }
        if data.compound("components").is_some_and(Compound::is_empty) {
            data.remove("components");
        }
        Self {
            age: AtomicI64::new(age),
            rest: TickScratch::default(),
            exit,
            exact,
            extra: (!data.is_empty()).then(|| Box::new(data)),
        }
    }

    pub fn save(&self, data: Compound) -> Compound {
        let mut data = self.show(data.with("components", Compound::new()));
        for (key, value) in self.extra().into_iter().flat_map(Compound::iter) {
            data.insert(key, value.clone());
        }
        data
    }

    /// Adds what a client is sent. It draws the beam from the age.
    pub fn show(&self, mut data: Compound) -> Compound {
        data.insert("Age", self.age.load(Relaxed));
        if let Some(exit) = self.exit {
            data.insert("exit_portal", Tag::int_array(vec![exit.x, exit.y, exit.z]));
        }
        if self.exact {
            data.insert("ExactTeleport", true);
        }
        data
    }

    /// One tick older. True if that makes it rest.
    pub fn tick(&self) -> bool {
        let age = self.age.load(Relaxed).wrapping_add(1);
        self.age.store(age, Relaxed);
        let pulse = age % PULSE == 0;
        self.rest.set(if pulse {
            REST
        } else {
            self.rest.get().saturating_sub(1)
        });
        pulse
    }
}

impl World {
    pub(crate) fn gateway(&self, pos: BlockPos) -> Option<&Gateway> {
        let entity = self
            .loaded(ChunkPos::of_block(pos))?
            .block_entity(LocalPos::from_block(pos)?)?;
        match &entity.data {
            BlockEntityData::Gateway(gateway) => Some(gateway),
            _ => None,
        }
    }

    /// Remembers where a gateway leads.
    pub(crate) fn lead_gateway(&mut self, pos: BlockPos, exit: BlockPos) {
        if let Some(BlockEntityData::Gateway(gateway)) =
            self.block_entity_mut(pos).map(|entity| &mut entity.data)
        {
            gateway.exit = Some(exit);
        }
    }

    /// Something is in a gateway. Returns nothing if it is resting, which
    /// this starts otherwise, and then whether it announces the visit. As
    /// recorded, it only does when no part of the visitor reaches past it to
    /// the south, east or top, and that also makes the rest a tick longer.
    pub(crate) fn touch_gateway(&self, pos: BlockPos, body: &Aabb) -> Option<bool> {
        let gateway = self.gateway(pos)?;
        if gateway.rest.get() > 0 {
            return None;
        }
        let corner = body.max.map(|v| (v - 1e-5).floor() as i32);
        let told = corner == [pos.x, pos.y, pos.z];
        gateway.rest.set(REST + u16::from(told));
        Some(told)
    }
}
