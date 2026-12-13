//! The standalone block simulator. Keep the implementation beside Game so
//! the public crate needs no access to the server's internals.

use std::{rc::Rc, time::Duration};

use glowberry_data::{BlockState, ParseBlockStateError, block, property::FACING};
use glowberry_light::Height;
use glowberry_protocol::item::ItemStack;
pub use glowberry_protocol::packets::block::BlockPos as Pos;

use super::{BlockWorld, Game, Shared, World, commands::Commands, flags};
use crate::{
    Config,
    block::{HORIZONTAL, is_daylight_detector},
    host::Host,
    world::{Traced, embedded::Bounds},
};

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum Error {
    #[error("unknown block {0}")]
    UnknownBlock(String),
    #[error("invalid block state {0}")]
    BadState(String),
    #[error("outside the simulation at {0:?}")]
    OutOfBounds(Pos),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Change {
    pub tick: u64,
    pub pos: Pos,
    pub state: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Event {
    pub tick: u64,
    pub pos: Pos,
    pub kind: u8,
    pub data: u8,
}

fn parse(text: &str) -> Result<BlockState, Error> {
    text.parse().map_err(|error| match error {
        ParseBlockStateError::UnknownBlock => Error::UnknownBlock(text.into()),
        _ => Error::BadState(text.into()),
    })
}

/// A bounded, initially empty overworld. Only edited chunks need storage.
pub struct Sim {
    host: Rc<Host>,
    game: Game,
    // Hold compact state ids until the caller asks for strings.
    changes: Vec<(u64, Pos, BlockState)>,
    events: Vec<Event>,
}

impl Sim {
    /// Both corners are inclusive. Heights must fit in the overworld.
    pub fn new(min: Pos, max: Pos) -> Self {
        let bounds = Bounds { min, max };
        let height = Height::OVERWORLD;
        assert!(
            bounds.contains(min) && min.y >= height.min_y && max.y < height.max_y(),
            "simulation corners must be ordered and within overworld height: {min:?} to {max:?}"
        );
        let host = Host::new(Box::new(|| Duration::ZERO), 42);
        let game = host.run(|| {
            let world = World::simulation(bounds);
            Game::with_commands(
                Shared::local(Config::local_defaults()),
                world,
                Commands::empty(),
            )
        });
        Self {
            host,
            game,
            changes: Vec::new(),
            events: Vec::new(),
        }
    }

    fn check(&self, pos: Pos) -> Result<(), Error> {
        if self.game.world.bounds.unwrap().contains(pos) {
            Ok(())
        } else {
            Err(Error::OutOfBounds(pos))
        }
    }

    fn edit<T>(&mut self, apply: impl FnOnce(&mut BlockWorld<'_>) -> T) -> T {
        let game = &mut self.game;
        let result = self.host.run(|| {
            let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
            let result = apply(&mut level);
            let effects = level.effects;
            game.apply_effects(effects);
            result
        });
        self.record();
        result
    }

    /// Write a state as setblock does, notifying neighbours.
    pub fn set(&mut self, pos: Pos, state: &str) -> Result<(), Error> {
        self.fill(pos, pos, state)
    }

    /// Place at this exact position, using the block's player placement rules.
    /// A blocked or unsupported placement returns `BadState` without writing.
    pub fn place(&mut self, pos: Pos, state: &str) -> Result<(), Error> {
        self.check(pos)?;
        let requested = parse(state)?;
        let item = ItemStack::new(requested.block().as_item(), 1, None);
        let mut actor = super::redstone::builder(pos, &item);
        // Keep just the explicit keys. The parser has checked their values.
        let keys = state
            .split_once('[')
            .into_iter()
            .flat_map(|(_, properties)| properties.split(','))
            .filter_map(|pair| pair.split_once('=').map(|(key, _)| key.trim()));
        // Face along the requested axis so a repeater checks the right sides for locking.
        if keys.clone().any(|key| key == "facing")
            && let Some(facing) = requested.get(FACING)
            && let Some(turn) = HORIZONTAL.iter().position(|&dir| dir == facing)
        {
            actor.yaw = turn as f32 * 90.0;
        }
        self.edit(|level| {
            level.place_at(&actor, pos, requested.block(), |mut placed| {
                // Dust always takes its shape and power from the circuit.
                if requested.block() != block::REDSTONE_WIRE.block() {
                    for key in keys {
                        placed = placed.with_str(key, requested.get_str(key)?)?;
                    }
                }
                Some(placed)
            })
        })
        .ok_or_else(|| Error::BadState(state.into()))
    }

    /// Fill between any two opposite corners, inclusive, with x changing fastest.
    pub fn fill(&mut self, min: Pos, max: Pos, state: &str) -> Result<(), Error> {
        self.check(min)?;
        self.check(max)?;
        let state = parse(state)?;
        self.edit(|level| {
            let range = |a: i32, b: i32| a.min(b)..=a.max(b);
            for z in range(min.z, max.z) {
                for y in range(min.y, max.y) {
                    for x in range(min.x, max.x) {
                        level.set_block(Pos::new(x, y, z), state, flags::DEFAULT);
                    }
                }
            }
        });
        Ok(())
    }

    /// Use the block as a player with an empty hand.
    pub fn use_block(&mut self, pos: Pos) -> Result<(), Error> {
        self.check(pos)?;
        if is_daylight_detector(self.game.world.block(pos)) {
            self.game.world.settle_simulation_light();
        }
        self.edit(|level| level.use_empty_hand(pos));
        Ok(())
    }

    /// Run the server's block phases in order. There are no players to
    /// drive random ticks and no entities to tick between the two queues.
    pub fn step(&mut self) -> u64 {
        let game = &mut self.game;
        self.host.run(|| {
            game.world.tick_simulation();
            game.world.step_time_and_weather();
            game.run_scheduled_ticks();
            game.run_block_events();
            game.tick_block_entities();
        });
        self.record();
        self.tick()
    }

    pub fn tick(&self) -> u64 {
        self.game.world.game_time() as u64
    }

    /// Full state text, including default properties. Outside reads as void air.
    pub fn get(&self, pos: Pos) -> String {
        self.game.world.block(pos).to_string()
    }

    pub fn state_id(&self, pos: Pos) -> u32 {
        self.game.world.block(pos).id().into()
    }

    fn record(&mut self) {
        let tick = self.tick();
        for entry in self.game.world.trace.as_mut().unwrap().drain(..) {
            match entry {
                Traced::Set(pos, state) => self.changes.push((tick, pos, state)),
                #[cfg(test)]
                Traced::Event(_) => {}
                Traced::Executed(event) => self.events.push(Event {
                    tick,
                    pos: event.pos,
                    kind: event.kind,
                    data: event.data,
                }),
            }
        }
        self.game.changes.chunks.clear();
    }

    /// Every write in order, including temporary moving pistons.
    pub fn drain_changes(&mut self) -> Vec<Change> {
        self.changes
            .drain(..)
            .map(|(tick, pos, state)| Change {
                tick,
                pos,
                state: state.to_string(),
            })
            .collect()
    }

    /// Events accepted by their blocks, in execution order. The tick is the
    /// step that ran the event, even if an earlier edit queued it.
    pub fn drain_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }
}

#[test]
fn standalone_air_fill_keeps_untouched_chunks_sparse() {
    let min = Pos::new(0, 0, 0);
    let max = Pos::new(159, 0, 159);
    let mut sim = Sim::new(min, max);
    sim.fill(min, max, "air").unwrap();
    assert_eq!(sim.game.world.loaded_chunks(), 0);

    sim.set(min, "stone").unwrap();
    sim.fill(min, max, "air").unwrap();
    assert_eq!(sim.game.world.loaded_chunks(), 1);
    assert_eq!(sim.get(min), "minecraft:air");
}
