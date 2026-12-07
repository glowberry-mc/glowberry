use std::collections::{BTreeSet, HashMap};

use patinamc_data::{BlockId, FluidId, SoundEventId};
use patinamc_data::{
    BlockState, block,
    property::{LEVEL, WATERLOGGED},
};
use patinamc_nbt::Compound;
use patinamc_protocol::packets::block::{BlockPos, LevelEvent, Sound};

use super::{Behaviour, DirectionExt, NEIGHBOUR_ORDER, NeighbourChange, Rules, relative};
use crate::{
    block_entity::{
        BlockEntityData,
        furnace::{Furnace, FurnaceKind},
    },
    world::{World, chunk::ChunkPos, fluid},
};

/// What a block write does besides changing the block. Values match
/// vanilla's, which decide what reaches neighbours.
pub mod flags {
    /// Vanilla's direct neighbour notification flag. Shape updates have their own flag.
    pub const NOTIFY: u32 = 1;
    /// Send the change to clients.
    pub const SEND: u32 = 2;
    /// Leave the neighbours' shapes alone.
    pub const NO_RESHAPE: u32 = 16;
    /// A neighbour that breaks because of this drops nothing.
    pub const NO_DROPS: u32 = 32;
    pub const DEFAULT: u32 = NOTIFY | SEND;
}

/// How far one write may ripple through neighbours before it stops, as in vanilla.
const RIPPLE_BUDGET: u32 = 512;

/// Block changes waiting for the end of the tick, which is when vanilla sends
/// them, by chunk.
#[derive(Default)]
pub struct Changes {
    /// Chunks with any change, so their light gets rebuilt, and the changes
    /// clients need to see, as section y then section-relative position.
    pub chunks: HashMap<ChunkPos, BTreeSet<(i32, u16)>>,
}

impl Changes {
    fn record(&mut self, pos: BlockPos, send: bool) {
        let changed = self.chunks.entry(ChunkPos::of_block(pos)).or_default();
        if send {
            let relative = ((pos.x & 15) << 8 | (pos.z & 15) << 4 | (pos.y & 15)) as u16;
            changed.insert((pos.y >> 4, relative));
        }
    }
}

/// Something the game loop sends straight away rather than at the end of the tick.
#[derive(Debug)]
pub enum Effect {
    /// A `level_event` for everyone within 64 blocks except `except`.
    Event {
        except: Option<i32>,
        event: LevelEvent,
    },
    /// A sound for everyone in earshot except `except`.
    Sound { except: Option<i32>, sound: Sound },
    /// The block at `pos` wants its scheduled tick in `delay` ticks.
    ScheduleTick {
        pos: BlockPos,
        block: BlockId,
        delay: u32,
    },
    /// The fluid at `pos` wants a scheduled tick.
    ScheduleFluid {
        pos: BlockPos,
        fluid: FluidId,
        delay: u32,
    },
    /// A block broke on its own, as a torch does when its wall goes, and
    /// drops its loot with no tool.
    Drops { pos: BlockPos, state: BlockState },
    /// A player right-clicked a block that opens a container screen.
    OpenMenu { entity_id: i32, pos: BlockPos },
    FallingBlock {
        pos: BlockPos,
        state: BlockState,
        damage_per_block: f32,
        block_entity: Option<Box<Compound>>,
    },
}

/// Somewhere blocks live: the world, or a scratch area in tests.
pub trait Blocks {
    /// The block at `pos`: void air outside the world or loaded chunks.
    fn block(&self, pos: BlockPos) -> BlockState;
    /// Light before any daylight or weather adjustment.
    fn brightness(&self, _pos: BlockPos) -> u8 {
        15
    }
    fn block_entity_data(&self, _pos: BlockPos) -> Option<Box<Compound>> {
        None
    }
    /// Sets a block and returns the old one, or `None` where blocks can't be set.
    fn set_block(&mut self, pos: BlockPos, state: BlockState) -> Option<BlockState>;
}

impl Blocks for World {
    fn block(&self, pos: BlockPos) -> BlockState {
        World::block(self, pos)
    }

    fn brightness(&self, pos: BlockPos) -> u8 {
        World::brightness(self, pos)
    }

    fn block_entity_data(&self, pos: BlockPos) -> Option<Box<Compound>> {
        self.block_entity(pos)
            .map(|be| Box::new(be.data.save_nbt(pos)))
    }

    fn set_block(&mut self, pos: BlockPos, state: BlockState) -> Option<BlockState> {
        let old = World::set_block(self, pos, state)?;
        if old.block() != state.block()
            && state.block().data().block_entity_type().is_some()
            && let Some(kind) = FurnaceKind::from_id(state.block().name())
        {
            self.set_block_entity(pos, BlockEntityData::Furnace(Box::new(Furnace::new(kind))));
        }
        Some(old)
    }
}

/// The world as block logic sees it: reads, and writes that let the
/// neighbours react and record what clients need to hear about.
pub struct BlockWorld<'a> {
    world: &'a mut dyn Blocks,
    pub rules: &'a Rules,
    changes: &'a mut Changes,
    generating: bool,
    pub effects: Vec<Effect>,
}

impl<'a> BlockWorld<'a> {
    pub fn new(world: &'a mut dyn Blocks, rules: &'a Rules, changes: &'a mut Changes) -> Self {
        Self {
            world,
            rules,
            changes,
            generating: false,
            effects: Vec::new(),
        }
    }

    pub fn for_generation(
        world: &'a mut dyn Blocks,
        rules: &'a Rules,
        changes: &'a mut Changes,
    ) -> Self {
        let mut level = Self::new(world, rules, changes);
        level.generating = true;
        level
    }

    pub fn behaviour(&self, state: BlockState) -> &'static Behaviour {
        let behaviour = self.rules.behaviour(state);
        if self.generating {
            behaviour.generation.unwrap_or(behaviour)
        } else {
            behaviour
        }
    }

    pub fn block(&self, pos: BlockPos) -> BlockState {
        self.world.block(pos)
    }

    pub fn brightness(&self, pos: BlockPos) -> u8 {
        self.world.brightness(pos)
    }

    /// Whether `pos` holds still water, the only water placement fills from.
    pub fn is_water_source(&self, pos: BlockPos) -> bool {
        let fluid = self.block(pos).data().fluid;
        fluid.is_source() && fluid.kind() == self.rules.vanilla.water
    }

    /// Whether `pos` holds any water, still or flowing.
    pub fn is_water(&self, pos: BlockPos) -> bool {
        let kind = self.block(pos).data().fluid.kind();
        kind == self.rules.vanilla.water || kind == self.rules.vanilla.flowing_water
    }

    /// Writes a block, then lets the neighbours react. Returns whether
    /// anything changed: not if the chunk isn't loaded or the block was
    /// already there.
    pub fn set_block(&mut self, pos: BlockPos, state: BlockState, flags: u32) -> bool {
        self.write(pos, state, flags, RIPPLE_BUDGET)
    }

    fn write(&mut self, pos: BlockPos, state: BlockState, flags: u32, budget: u32) -> bool {
        let Some(old) = self.world.set_block(pos, state).filter(|&old| old != state) else {
            return false;
        };
        self.changes.record(pos, flags & flags::SEND != 0);
        if self.quench_lava(pos, state, budget) {
            return true;
        }
        if budget > 0 && !state.data().fluid.is_empty() && flags & flags::NOTIFY == 0 {
            for direction in fluid::NOTIFY_ORDER {
                let at = relative(pos, direction);
                self.quench_lava(at, self.block(at), budget - 1);
            }
        }
        (self.behaviour(state).on_write)(self, pos, state, old);
        let state = self.block(pos);
        if flags & flags::NOTIFY != 0 {
            for direction in fluid::NOTIFY_ORDER {
                let at = relative(pos, direction);
                let neighbour = self.block(at);
                // A solidifying block notifies lava further along the seam.
                if budget > 0 && self.quench_lava(at, neighbour, budget - 1) {
                    continue;
                }
                (self.behaviour(neighbour).neighbour_changed)(self, at, neighbour);
            }
        }
        if budget > 0 && (flags & flags::NO_RESHAPE == 0 || flags & flags::NOTIFY != 0) {
            // Neighbours always send their changes and drop their items.
            self.ripple(
                pos,
                state,
                flags & !(flags::NOTIFY | flags::NO_DROPS),
                budget - 1,
            );
        }
        true
    }

    fn quench_lava(&mut self, pos: BlockPos, state: BlockState, budget: u32) -> bool {
        let Some(solid) = fluid::quenched(self, pos, state) else {
            return false;
        };
        self.write(pos, solid, flags::DEFAULT, budget);
        self.level_event(None, fluid::LAVA_EXTINGUISH, pos, 0);
        true
    }

    /// Lets each neighbour of `pos` react to `state` arriving there, in
    /// vanilla's order. A neighbour that turns to air breaks.
    fn ripple(&mut self, pos: BlockPos, state: BlockState, flags: u32, budget: u32) {
        for direction in NEIGHBOUR_ORDER {
            let at = relative(pos, direction);
            let before = self.block(at);
            let change = NeighbourChange {
                pos: at,
                state: before,
                direction: direction.opposite(),
                neighbour: state,
            };
            let behaviour = self.behaviour(before);
            (behaviour.schedule_neighbour_ticks)(self, change);
            if flags & flags::NO_RESHAPE != 0 {
                continue;
            }
            let after = (behaviour.reshape)(self, change);
            if after == before {
                continue;
            }
            if after.data().is_air() {
                self.break_at(at, budget);
            } else {
                self.write(at, after, flags, budget);
            }
        }
    }

    /// Breaks a block that lost its support: everyone sees it break, it
    /// drops its loot, and any water it held stays.
    pub fn break_unsupported(&mut self, pos: BlockPos) {
        self.break_at(pos, RIPPLE_BUDGET);
    }

    /// Direct neighbour notifications can drop a block without a break event.
    pub fn remove_unsupported(&mut self, pos: BlockPos) {
        let state = self.block(pos);
        self.effects.push(Effect::Drops { pos, state });
        let remains = self.fluid_left_behind(state);
        self.set_block(pos, remains, flags::SEND);
    }

    fn break_at(&mut self, pos: BlockPos, budget: u32) -> bool {
        let state = self.block(pos);
        if state.data().is_air() {
            return false;
        }
        // Fire goes out quietly.
        if !self.rules.is_fire(state) {
            self.level_event(None, LevelEvent::DESTROY_BLOCK, pos, i32::from(state.id()));
        }
        self.effects.push(Effect::Drops { pos, state });
        let remains = self.fluid_left_behind(state);
        self.write(pos, remains, flags::DEFAULT, budget)
    }

    /// Takes a block away, leaving whatever fluid it held.
    pub fn clear_block(&mut self, pos: BlockPos) -> bool {
        let remains = self.fluid_left_behind(self.block(pos));
        self.set_block(pos, remains, flags::DEFAULT)
    }

    /// Replaces the block with its fluid and lets the game thread spawn its entity.
    pub fn start_fall(&mut self, pos: BlockPos, state: BlockState, damage_per_block: f32) {
        let block_entity = self.world.block_entity_data(pos);
        if self.clear_block(pos) {
            self.effects.push(Effect::FallingBlock {
                pos,
                state: state.with(WATERLOGGED, false).unwrap_or(state),
                damage_per_block,
                block_entity,
            });
        }
    }

    /// The fluid a block holds, as a block: air, or water or lava at the
    /// matching `level`.
    pub fn fluid_left_behind(&self, state: BlockState) -> BlockState {
        let fluid = state.data().fluid;
        if fluid.is_empty() {
            return block::AIR;
        }
        let kind = fluid.kind();
        let base = if kind == self.rules.vanilla.water || kind == self.rules.vanilla.flowing_water {
            block::WATER
        } else {
            block::LAVA
        };
        // Sources are level 0. Flowing fluid counts down from 8 as it
        // spreads, and falling fluid adds 8.
        let level = match fluid.is_source() {
            true => 0,
            false => 8 - fluid.amount().min(8) + 8 * u8::from(fluid.is_falling()),
        };
        base.with(LEVEL, level).unwrap_or(base)
    }

    /// A block sound at the centre of `pos`, for everyone but `except`, who
    /// plays it themselves.
    pub fn play_sound(
        &mut self,
        except: Option<i32>,
        pos: BlockPos,
        sound: &str,
        volume: f32,
        pitch: f32,
    ) {
        let Some(sound) = SoundEventId::from_name(sound) else {
            return;
        };
        let position = [pos.x, pos.y, pos.z].map(|c| f64::from(c) + 0.5);
        self.effects.push(Effect::Sound {
            except,
            sound: Sound {
                sound,
                source: Sound::BLOCKS,
                position,
                volume,
                pitch,
                seed: 0,
            },
        });
    }

    /// Asks for the block's scheduled tick after `delay` ticks.
    pub fn schedule_tick(&mut self, pos: BlockPos, delay: u32) {
        self.effects.push(Effect::ScheduleTick {
            pos,
            block: self.block(pos).block(),
            delay,
        });
    }

    pub fn schedule_fluid(&mut self, pos: BlockPos, fluid: FluidId, delay: u32) {
        self.effects
            .push(Effect::ScheduleFluid { pos, fluid, delay });
    }

    pub fn open_menu(&mut self, entity_id: i32, pos: BlockPos) {
        self.effects.push(Effect::OpenMenu { entity_id, pos });
    }

    /// A `level_event` for players within 64 blocks.
    pub fn level_event(&mut self, except: Option<i32>, event: i32, pos: BlockPos, data: i32) {
        self.effects.push(Effect::Event {
            except,
            event: LevelEvent {
                event,
                pos,
                data,
                global: false,
            },
        });
    }
}
