//! The standalone block simulator. Keep the implementation beside Game so
//! the public crate needs no access to the server's internals.

use std::{rc::Rc, time::Duration};

use glowberry_data::{BlockState, ParseBlockStateError};
pub use glowberry_protocol::packets::block::BlockPos as Pos;

use super::{BlockWorld, Game, Shared, World, commands::Commands, flags};
use crate::{
    Config,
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
        let host = Host::new(Box::new(|| Duration::ZERO), 42);
        let game = host.run(|| {
            let bounds = Bounds { min, max };
            let world = World::simulation(bounds);
            assert!(bounds.contains(min) && min.y >= world.min_y() && max.y <= world.max_y());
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

    fn edit(&mut self, apply: impl FnOnce(&mut BlockWorld<'_>)) {
        let game = &mut self.game;
        self.host.run(|| {
            let mut level = BlockWorld::new(&mut game.world, &game.rules, &mut game.changes);
            apply(&mut level);
            let effects = level.effects;
            game.apply_effects(effects);
        });
        self.record();
    }

    /// Write a state as setblock does, notifying neighbours.
    pub fn set(&mut self, pos: Pos, state: &str) -> Result<(), Error> {
        self.fill(pos, pos, state)
    }

    /// Shape a state against neighbouring blocks before writing it.
    pub fn place(&mut self, pos: Pos, state: &str) -> Result<(), Error> {
        self.check(pos)?;
        let state = parse(state)?;
        self.edit(|level| {
            let shaped = level.shaped_by_neighbours(pos, state);
            level.set_block(pos, shaped, flags::DEFAULT);
        });
        Ok(())
    }

    /// Write an inclusive region in probe order, with x changing fastest.
    pub fn fill(&mut self, min: Pos, max: Pos, state: &str) -> Result<(), Error> {
        self.check(min)?;
        self.check(max)?;
        let state = parse(state)?;
        self.edit(|level| {
            for z in min.z..=max.z {
                for y in min.y..=max.y {
                    for x in min.x..=max.x {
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
                Traced::Event(event) => self.events.push(Event {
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

    /// Block events in queue order, as recorded by the redstone probe.
    pub fn drain_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }
}
