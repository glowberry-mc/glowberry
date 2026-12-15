use super::{Behaviour, BlockWorld, Blocks, Effect, Interact, ItemPlacement, Support};
use crate::{MovingBlock, scheduled::TickStorage};
use glowberry_data::{BlockState, ItemId, property::Direction};
use glowberry_protocol::packets::block::BlockPos;

/// Maps block states and items to the behaviour registered by this host.
pub trait Registry<W: Host> {
    fn behaviour(&self, state: BlockState) -> &'static Behaviour<W>;
    fn interact(&self, state: BlockState) -> Interact<W> {
        self.behaviour(state).interact
    }
    fn item(&self, item: ItemId) -> ItemPlacement;
    fn face_supports(&self, state: BlockState, face: Direction, support: Support) -> bool;
    fn counts_as_solid(&self, state: BlockState) -> bool;
    fn is_door(&self, state: BlockState) -> bool;
    fn is_fire(&self, state: BlockState) -> bool;
}

/// Daylight detectors read sky light before darkening and the current sun angle.
pub trait Sky {
    fn sky_light(&self, pos: BlockPos) -> u8;
    fn sky_darken(&self) -> u8;
    fn sun_angle(&self) -> f32;
}

/// Storage that outlives an update. The host owns persistence and inventory access.
pub trait BlockEntities {
    fn comparator(&self, pos: BlockPos) -> Option<u8>;
    fn set_comparator(&mut self, pos: BlockPos, signal: u8);
    fn inventory_signal(&self, _pos: BlockPos, _state: BlockState) -> u8 {
        0
    }
    fn viewers(&self, _pos: BlockPos) -> u8 {
        0
    }
    fn moving_block(&self, pos: BlockPos) -> Option<MovingBlock>;
    fn start_moving(&mut self, pos: BlockPos, moving: MovingBlock);
    fn advance_moving(&mut self, pos: BlockPos, moving: MovingBlock);
    fn remove_moving(&mut self, pos: BlockPos);
}

/// World services used by a block callback. Associated types keep each host
/// concrete, including its borrowed view of players and entities.
pub trait Host: Sized + 'static + Blocks<Self> + TickStorage + Sky + BlockEntities {
    type Entities<'a>: super::EntityView;
    type Rules: Registry<Self>;
    type Random;
    type BlockRandom;
    type Dispense;
    const CHEST: Behaviour<Self> = Behaviour::DEFAULT;
    fn random_tick(_: &mut BlockWorld<'_, Self>, _: BlockPos, _: BlockState, _: &mut Self::Random) {
    }
    fn block_random(&mut self) -> &mut Self::BlockRandom;
    fn tnt_angle(&mut self) -> f64 {
        0.
    }
    fn tnt_explodes(&self) -> bool {
        true
    }
    fn fire_radius(&self) -> i32 {
        0
    }
    /// Pause the tick run while the host resolves a dispenser target.
    fn pause(_: &Self::Dispense) -> bool {
        false
    }
    fn dispense(_: &mut BlockWorld<'_, Self>, _: BlockPos, _: BlockState) {}
    fn schedule_fluid(&mut self, pos: BlockPos, state: BlockState);
    fn waterlog(level: &mut BlockWorld<'_, Self>, pos: BlockPos, wet: BlockState);
    /// Record the position of a deferred effect in an ordered probe trace.
    fn trace_effect(&mut self, _index: usize) {}
    fn torch_toggles(&mut self) -> &mut Vec<(BlockPos, i64)>;
    fn handling_tick(&self) -> bool;
    fn bounds(&self) -> Option<Bounds> {
        None
    }
    fn piston_drop(&self, pos: BlockPos, state: BlockState) -> Option<Effect<Self::Dispense>> {
        Some(Effect::Drops { pos, state })
    }
}

#[derive(Clone, Copy)]
pub struct Bounds {
    pub min: BlockPos,
    pub max: BlockPos,
}

impl Bounds {
    pub fn contains(self, pos: BlockPos) -> bool {
        (self.min.x..=self.max.x).contains(&pos.x)
            && (self.min.y..=self.max.y).contains(&pos.y)
            && (self.min.z..=self.max.z).contains(&pos.z)
    }
}
