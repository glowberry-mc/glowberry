//! A bounded host for the same update engine the game thread uses.
mod grid;
use crate::{
    block::{
        BlockWorld, Blocks, Bounds, Changes, Effect, HORIZONTAL, flags, fluid, interact::builder,
        vanilla::redstone::is_daylight_detector,
    },
    scheduled::{Kind, TickStorage},
};
use glowberry_data::{BlockState, ParseBlockStateError, block, property::FACING};
use glowberry_light::Height;
use glowberry_protocol::item::ItemStack;
pub use glowberry_protocol::packets::block::BlockPos as Pos;
use grid::Grid;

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
    world: Grid,
    changes: Changes,
    events: Vec<Event>,
}

impl Sim {
    /// Both corners are inclusive. Heights must fit in the overworld.
    pub fn new(min: Pos, max: Pos) -> Self {
        Self::with_wires(min, max, false)
    }

    /// Use the same wire walk as a world created with redstone_experiments.
    pub fn experimental_redstone(min: Pos, max: Pos) -> Self {
        Self::with_wires(min, max, true)
    }

    fn with_wires(min: Pos, max: Pos, experimental: bool) -> Self {
        let bounds = Bounds { min, max };
        let height = Height::OVERWORLD;
        assert!(
            bounds.contains(min) && min.y >= height.min_y && max.y < height.max_y(),
            "simulation corners must be ordered and within overworld height: {min:?} to {max:?}"
        );
        Self {
            world: Grid::new(bounds, experimental),
            changes: Changes::default(),
            events: Vec::new(),
        }
    }
    fn check(&self, pos: Pos) -> Result<(), Error> {
        if self.world.bounds.contains(pos) {
            Ok(())
        } else {
            Err(Error::OutOfBounds(pos))
        }
    }

    fn edit<T>(&mut self, apply: impl FnOnce(&mut BlockWorld<'_, Grid>) -> T) -> T {
        let rules = self.world.rules;
        let mut level = BlockWorld::new(&mut self.world, &rules, &mut self.changes);
        let result = apply(&mut level);
        for effect in level.effects {
            match effect {
                Effect::BlockEvent(event) => self.events.push(Event {
                    tick: self.tick(),
                    pos: event.pos,
                    kind: event.kind,
                    data: event.data,
                }),
                Effect::ScheduleFluid { pos, fluid, delay } => {
                    self.world
                        .schedule_tick(Kind::Fluid, pos, fluid.0, delay, 0)
                }
                Effect::ScheduleTick { pos, block, delay } => {
                    self.world.schedule_block_tick(pos, block, delay)
                }
                _ => {}
            }
        }
        self.changes.chunks.clear();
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
        let mut actor = builder(pos, &item);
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
        if is_daylight_detector(self.world.block(pos)) {
            self.world.settle_light();
        }
        self.edit(|level| level.use_empty_hand(pos));
        Ok(())
    }

    /// Run the server's block phases in order. There are no players to
    /// drive random ticks and no entities to tick between the two queues.
    pub fn step(&mut self) -> u64 {
        self.world.time += 1;
        self.world.handling = true;
        self.world.settle_light();
        self.world.begin_block_ticks();
        while self.edit(|level| level.run_block_ticks()).is_some() {}
        let due = self.world.due_ticks(Kind::Fluid);
        if !due.is_empty() {
            self.edit(|level| {
                for (pos, id) in due {
                    fluid::tick(level, pos, id, fluid::Flows::new(true, false, false));
                }
            });
        }
        self.edit(|level| level.run_block_events());
        self.world.handling = false;
        let mut moving = std::mem::take(&mut self.world.moving);
        if !moving.is_empty() {
            self.edit(|level| level.advance_pistons(&mut moving, |_, _, _| {}));
            moving.append(&mut self.world.moving);
            self.world.moving = moving;
        }
        if self.tick().is_multiple_of(20) && !self.world.detectors.is_empty() {
            let mut detectors = std::mem::take(&mut self.world.detectors);
            self.edit(|level| level.update_daylight(&mut detectors));
            detectors.append(&mut self.world.detectors);
            self.world.detectors = detectors;
        }
        self.tick()
    }

    pub fn tick(&self) -> u64 {
        self.world.game_time() as u64
    }

    /// Full state text, including default properties. Outside reads as void air.
    pub fn get(&self, pos: Pos) -> String {
        self.world.block(pos).to_string()
    }

    pub fn state_id(&self, pos: Pos) -> u32 {
        self.world.block(pos).id().into()
    }

    /// Every write in order, including temporary moving pistons.
    pub fn drain_changes(&mut self) -> Vec<Change> {
        self.world
            .writes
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
    assert_eq!(sim.world.chunk_count(), 0);

    sim.set(min, "stone").unwrap();
    sim.fill(min, max, "air").unwrap();
    assert_eq!(sim.world.chunk_count(), 1);
    assert_eq!(sim.get(min), "minecraft:air");
}

#[test]
fn rising_bubbles_queue_kelp_water_in_shape_order() {
    use crate::scheduled::ChunkPos;
    // The fluid probe's bubble_kelp layout, with heights relative to the pool.
    let min = Pos::new(1, -1, 5);
    let max = Pos::new(14, 3, 9);
    let mut sim = Sim::new(min, max);
    sim.fill(min, max, "stone").unwrap();
    sim.fill(Pos::new(2, 0, 6), Pos::new(13, 2, 8), "water")
        .unwrap();
    for x in [3, 11] {
        sim.set(Pos::new(x, 0, 7), "kelp").unwrap();
    }
    for x in [5, 9] {
        sim.fill(Pos::new(x, 0, 7), Pos::new(x, 1, 7), "kelp_plant")
            .unwrap();
        sim.set(Pos::new(x, 2, 7), "kelp").unwrap();
    }
    let tip = Pos::new(7, 1, 7);
    sim.set(tip, "kelp").unwrap();
    while sim.tick() < 7 {
        sim.step();
    }
    for (x, base) in [(4, "magma_block"), (10, "soul_sand"), (7, "magma_block")] {
        sim.set(Pos::new(x, -1, 7), base).unwrap();
    }
    while sim.tick() < 27 {
        sim.step();
    }
    let at = ChunkPos { x: 0, z: 0 };
    let mut pending = Vec::new();
    sim.world
        .ticks(at)
        .unwrap()
        .for_each_pending(Kind::Fluid, at, 27, |_, pos, delay, _| {
            if pos.y == 0 || pos == tip {
                assert_eq!(delay, 5);
                pending.push(pos);
            }
        });
    // West and east (including kelp), north and south, then the bubble
    // below the next one or the unsupported kelp above the last column.
    let mut expected = Vec::new();
    for x in [4, 10, 7] {
        expected.extend([
            Pos::new(x - 1, 0, 7),
            Pos::new(x + 1, 0, 7),
            Pos::new(x, 0, 6),
            Pos::new(x, 0, 8),
            if x == 7 { tip } else { Pos::new(x, 0, 7) },
        ]);
    }
    assert_eq!(pending, expected);
    assert_eq!(sim.world.block(tip).block(), block::KELP.block());
    sim.step();
    assert_eq!(sim.world.block(tip), block::WATER);
}

#[test]
fn experimental_fork_writes_each_distance_left_first() {
    let mut sim = Sim::experimental_redstone(Pos::new(0, 0, 0), Pos::new(6, 3, 6));
    sim.fill(Pos::new(0, 0, 0), Pos::new(6, 0, 6), "stone")
        .unwrap();
    let order = [(2, 3), (3, 3), (3, 2), (3, 4), (3, 1), (3, 5)].map(|(x, z)| Pos::new(x, 1, z));
    for pos in order.into_iter().rev() {
        sim.place(pos, "redstone_wire").unwrap();
    }
    sim.drain_changes();
    let source = Pos::new(1, 1, 3);
    for state in ["redstone_block", "air"] {
        sim.set(source, state).unwrap();
        let writes = sim.drain_changes();
        assert_eq!(writes[0].pos, source);
        assert!(
            writes[1..].iter().map(|write| write.pos).eq(order),
            "{writes:?}"
        );
    }
}

#[test]
fn experimental_wall_torch_turns_one_frame_towards_each_side() {
    let mut sim = Sim::experimental_redstone(Pos::new(0, 0, 0), Pos::new(6, 4, 6));
    sim.set(Pos::new(2, 2, 3), "stone").unwrap();
    sim.set(Pos::new(3, 2, 3), "redstone_wall_torch[facing=east]")
        .unwrap();
    let fans: Vec<_> = sim
        .changes
        .fans
        .iter()
        .filter(|(id, _)| *id == block::REDSTONE_WALL_TORCH.block())
        .map(|(_, f)| f.index())
        .collect();
    assert_eq!(fans, [38, 44, 10, 8, 14, 12]);
}

#[test]
fn experimental_piston_shares_motion_with_flower_blocks_and_head() {
    use glowberry_data::property::Direction::{East, West};
    let mut sim = Sim::experimental_redstone(Pos::new(0, 0, 0), Pos::new(10, 3, 6));
    sim.fill(
        Pos::new(3, 0, 3),
        Pos::new(9, 0, 3),
        "white_glazed_terracotta",
    )
    .unwrap();
    sim.set(Pos::new(3, 1, 3), "sticky_piston[facing=east]")
        .unwrap();
    sim.fill(Pos::new(4, 1, 3), Pos::new(6, 1, 3), "slime_block")
        .unwrap();
    sim.set(Pos::new(7, 1, 3), "poppy").unwrap();
    for (source, direction, count) in [("redstone_block", East, 5), ("air", West, 3)] {
        sim.changes.fans.clear();
        sim.set(Pos::new(2, 1, 3), source).unwrap();
        sim.step();
        let fans: Vec<_> = sim
            .changes
            .fans
            .iter()
            .filter(|(id, _)| {
                [block::SLIME_BLOCK, block::POPPY, block::PISTON_HEAD]
                    .iter()
                    .any(|b| b.block() == *id)
            })
            .map(|(_, f)| *f)
            .collect();
        assert_eq!(fans.len(), count);
        assert!(fans.iter().all(|f| f.front == direction && *f == fans[0]));
        for _ in 0..5 {
            sim.step();
        }
    }
}

#[test]
fn experimental_vanished_wire_does_not_notify_from_air() {
    let mut sim = Sim::experimental_redstone(Pos::new(0, 0, 0), Pos::new(12, 3, 12));
    sim.fill(Pos::new(3, 0, 7), Pos::new(10, 0, 7), "stone")
        .unwrap();
    sim.set(Pos::new(7, 0, 7), "tnt").unwrap();
    for x in [4, 6, 7, 8, 9, 10] {
        sim.place(Pos::new(x, 1, 7), "redstone_wire").unwrap();
    }
    sim.set(Pos::new(3, 1, 7), "redstone_block").unwrap();
    sim.changes.wire_calls.clear();
    sim.place(Pos::new(5, 1, 7), "redstone_wire").unwrap();
    assert_eq!(sim.get(Pos::new(7, 1, 7)), "minecraft:air");
    assert!(!sim.changes.wire_calls.is_empty());
    assert!(!sim.changes.wire_calls.contains(&Pos::new(7, 1, 6)));
}
