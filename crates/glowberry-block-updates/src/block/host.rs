use super::{BlockWorld, Blocks, Effect, vanilla::command::CommandSwitch};
use crate::{MovingBlock, scheduled::TickStorage};
use glowberry_data::BlockState;
use glowberry_protocol::packets::block::BlockPos;

/// Daylight detectors read sky light before darkening and the current sun angle.
pub trait Sky {
    /// Raw sky level (0 to 15) at the detector after pending light work.
    fn sky_light(&self, pos: BlockPos) -> u8;
    /// Darkening fixed at the start of this tick, before advancing time.
    fn sky_darken(&self) -> u8;
    /// Current sun angle in radians, including the new time of day.
    fn sun_angle(&self) -> f32;
}

/// Storage that outlives an update. The host owns persistence and inventory access.
pub trait BlockEntities {
    /// Read the stored output without creating an entity. None means absent.
    fn comparator(&self, pos: BlockPos) -> Option<u8>;
    /// Persist a changed output through the save barrier. Do not notify neighbours here.
    fn set_comparator(&mut self, pos: BlockPos, signal: u8);
    /// Read fullness across the whole container without opening it or generating loot. Empty by default.
    fn inventory_signal(
        &self,
        _pos: BlockPos,
        _state: BlockState,
        _entities: Option<&Self::Entities<'_>>,
    ) -> u8
    where
        Self: Host,
    {
        0
    }
    /// Current lid viewer count capped at 255. Trapped chests clamp this to signal strength. Defaults to zero.
    fn viewers(&self, _pos: BlockPos) -> u8 {
        0
    }
    /// The sound a player's head at `pos` was given for the note block under it.
    fn head_sound(&self, _pos: BlockPos) -> Option<&str> {
        None
    }
    /// What decides when the command block at `pos` runs. None without one, or
    /// in a host that runs no commands.
    fn command_switch(&self, _pos: BlockPos) -> Option<CommandSwitch> {
        None
    }
    /// Store it through the save barrier. Do not notify comparators here.
    fn set_command_switch(&mut self, _pos: BlockPos, _switch: CommandSwitch) {}
    /// Whether the structure block at `pos` had power when a neighbour last
    /// changed. None without one, or in a host that keeps no data for them.
    fn power_latch(&self, _pos: BlockPos) -> Option<bool> {
        None
    }
    /// Store it through the save barrier.
    fn set_power_latch(&mut self, _pos: BlockPos, _powered: bool) {}
    /// The mode and last power of a test block, if the host keeps them.
    fn test_block(
        &self,
        _pos: BlockPos,
    ) -> Option<(glowberry_data::property::TestBlockAction, bool)> {
        None
    }
    fn set_test_power(&mut self, _pos: BlockPos, _powered: bool) {}
    /// The spring at `pos` has settled over heat: its wait starts afresh. Nothing
    /// to do in a host whose springs keep no time.
    fn restart_spring(&mut self, _pos: BlockPos) {}
    /// Read a piston carrier without taking a mutable chunk or advancing it.
    fn moving_block(&self, pos: BlockPos) -> Option<MovingBlock>;
    /// Store the new carrier and append it once to the ordered piston list.
    fn start_moving(&mut self, pos: BlockPos, moving: MovingBlock);
    /// Persist the next step through the save barrier without reordering the list.
    fn advance_moving(&mut self, pos: BlockPos, moving: MovingBlock);
    /// Remove the carrier data. The engine retires the list entry during its pass.
    fn remove_moving(&mut self, pos: BlockPos);
}

/// World services used by a block callback. Associated types keep each host
/// concrete, including its borrowed view of players and entities.
pub trait Host:
    Sized + 'static + Blocks<Self> + TickStorage + Sky + BlockEntities + Policy
{
    /// Borrowed entity queries for one update. Use () when there are no entities.
    type Entities<'a>: super::EntityView;
    /// The shared registration table, optionally extended by host-specific rules.
    type Rules: std::ops::Deref<Target = super::Table<Self>>;
    /// Random stream supplied by the host when ticking a sampled block.
    type Random;
    /// The dimension stream shared by fire, block interactions and TNT.
    type BlockRandom;
    /// Draw a fresh age in 0..25 for a new vine or kelp tip, including during shape reads.
    fn tip_age() -> u8;
    /// A direct notification or shape update reached this block.
    fn debug_neighbour(&mut self, _pos: BlockPos) {}
    fn orientation_roll(
        &mut self,
        _pos: BlockPos,
        _source: glowberry_data::BlockId,
        _start: super::orientation::Start,
    ) -> u8 {
        Self::block_roll(self.block_random(), 24) as u8
    }
    fn wire_orientations(&mut self, _changes: &[(BlockPos, super::orientation::Frame)]) {}
    fn oriented_neighbour(
        &mut self,
        _pos: BlockPos,
        _source: glowberry_data::BlockId,
        _frame: Option<super::orientation::Frame>,
    ) {
    }
    /// Attribute the event to whoever is acting only for direct interactions.
    /// A block losing support can still dampen its own vibration.
    fn block_event_source(
        &mut self,
        _rules: &Self::Rules,
        _pos: BlockPos,
        _event: u16,
        _state: Option<BlockState>,
        _attributed: bool,
    ) {
    }
    /// Draw an integer in 0..n from the borrowed dimension stream. The bound is positive.
    fn block_roll(rng: &mut Self::BlockRandom, n: i32) -> i32;
    /// Draw a fraction in [0, 1) from the dimension stream for a block sound.
    fn block_pitch_draw(rng: &mut Self::BlockRandom) -> f32;
    /// Draw a fraction in [0, 1) from the gameplay stream when dripleaf tilts.
    fn sound_pitch_draw(&mut self) -> f32;
    /// Draw the extra 0 to 39 ticks before a dry coral check.
    fn coral_delay(&mut self) -> u32;
    /// Borrow the current stream. Never reseed it for an individual callback.
    fn block_random(&mut self) -> &mut Self::BlockRandom;
    /// Queue the fluid in a newly written state using the dimension delay. Never run it inline.
    fn schedule_fluid(&mut self, pos: BlockPos, state: BlockState);
    /// Registration table for writes made directly through the host.
    fn block_rules(&self) -> &Self::Rules;
    /// Record the insertion index for a deferred effect without changing its order. Optional.
    fn trace_effect(&mut self, _index: usize) {}
    /// Ordered burnout history shared by all torches in this dimension. Retain it across ticks.
    fn torch_toggles(&mut self) -> &mut Vec<(BlockPos, i64)>;
    /// Whether the current tick is still processing updates before piston advancement.
    fn handling_tick(&self) -> bool;
    /// Inclusive edit and piston limits for bounded simulations. None for a full world.
    fn bounds(&self) -> Option<Bounds> {
        None
    }
}
/// Game rules and actions that can call back into a host. The defaults suit
/// a world without players, inventories or a separate game loop.
pub trait Policy: Sized {
    /// Deferred work emitted by a dispenser. Use () if dispensing is disabled.
    type Dispense;
    /// Additional work for a sampled block, such as copper weathering. Defaults to no action.
    fn random_tick(_: &mut BlockWorld<'_, Self>, _: BlockPos, _: BlockState, _: &mut Self::Random)
    where
        Self: Host,
    {
    }
    /// Draw a launch angle in radians when priming TNT. Zero for hosts without entities.
    fn tnt_angle(&mut self) -> f64 {
        0.
    }
    /// Whether priming can create an explosive entity. Enabled by default.
    fn tnt_explodes(&self) -> bool {
        true
    }
    /// Player range for fire spread. Zero disables it (default), negative skips the player check.
    fn fire_radius(&self) -> i32 {
        0
    }
    /// Return true to suspend the scheduled tick run until the host handles this effect. Defaults to false.
    fn pause(_: &Self::Dispense) -> bool {
        false
    }
    /// Handle a due dispenser tick through the current queue. Empty dispensers can ignore it.
    fn dispense(_: &mut BlockWorld<'_, Self>, _: BlockPos, _: BlockState)
    where
        Self: Host,
    {
    }
    /// Capture loot while the block entity still belongs to the block being crushed.
    fn piston_drop(level: &mut BlockWorld<'_, Self>, pos: BlockPos, state: BlockState)
    where
        Self: Host,
    {
        level.effects.push(Effect::Drops { pos, state });
    }
}

#[derive(Clone, Copy)]
pub struct Bounds {
    pub min: BlockPos,
    pub max: BlockPos,
}

impl Bounds {
    #[inline]
    pub fn contains(self, pos: BlockPos) -> bool {
        (self.min.x..=self.max.x).contains(&pos.x)
            && (self.min.y..=self.max.y).contains(&pos.y)
            && (self.min.z..=self.max.z).contains(&pos.z)
    }
}
