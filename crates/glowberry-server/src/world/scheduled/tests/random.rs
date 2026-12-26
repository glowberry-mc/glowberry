//! Pending ticks against plain lists that are searched from end to end.
use std::collections::HashSet;

use glowberry_data::{BlockId, FluidId, block};

use super::*;
use crate::{
    checks::{Checked, compare, smaller},
    rng::Rng,
};

/// Those at the edge have a neighbour missing, so their ticks have to wait.
const LOADED: std::ops::RangeInclusive<i32> = -2..=1;
const KINDS: [Kind; 2] = [Kind::Block, Kind::Fluid];

#[derive(Clone, Copy, Debug)]
enum Step {
    /// Asks for tick `id` of `KINDS[kind]`.
    Ask {
        kind: usize,
        at: [i32; 3],
        id: u16,
        delay: u32,
        priority: i8,
    },
    /// Asks for a block tick in each block of a row, for a run worth sorting.
    Row {
        at: [i32; 3],
        id: u16,
        delay: u32,
    },
    Wait(i64),
    Take(usize),
    /// Runs the block ticks one by one and asks for another after each of the
    /// first few. Each time a block is asked if its own is still to come.
    Run {
        again: u32,
    },
    /// Takes a chunk to its saved form and brings it back `later`, straight
    /// from the write queue if it was still in there.
    Reload {
        chunk: [i32; 2],
        queued: bool,
        later: i64,
    },
}

#[derive(Clone, Copy, Debug)]
struct Pending {
    kind: usize,
    pos: BlockPos,
    id: u16,
    due: i64,
    priority: i8,
    order: i64,
}

impl Pending {
    fn chunk(&self) -> ChunkPos {
        ChunkPos::of_block(self.pos)
    }

    fn delay(&self, now: i64) -> i64 {
        (self.due - now).clamp(i32::MIN.into(), i32::MAX.into())
    }
}

/// Every tick in one list, in no order.
#[derive(Default)]
struct Plain(Vec<Pending>);

impl Plain {
    fn has(&self, kind: usize, pos: BlockPos, id: u16) -> bool {
        (self.0.iter()).any(|tick| (tick.kind, tick.pos, tick.id) == (kind, pos, id))
    }

    /// Each chunk offers its earliest due tick. Of those the one with the
    /// lowest priority goes first, then the one asked for first.
    fn take(&mut self, kind: usize, now: i64) -> Vec<(BlockPos, u16)> {
        let mut taken = Vec::new();
        loop {
            let offered = (0..self.0.len()).filter(|&i| {
                let tick = &self.0[i];
                let first = |other: &Pending| {
                    (tick.due, tick.priority, tick.order)
                        <= (other.due, other.priority, other.order)
                };
                let inside = LOADED.start() + 1..LOADED.end().to_owned();
                tick.kind == kind
                    && tick.due <= now
                    && inside.contains(&tick.chunk().x)
                    && inside.contains(&tick.chunk().z)
                    && (self.0.iter())
                        .filter(|other| other.kind == kind && other.chunk() == tick.chunk())
                        .all(first)
            });
            let next = offered.min_by_key(|&i| {
                let tick = &self.0[i];
                (tick.priority, tick.order, tick.chunk().x, tick.chunk().z)
            });
            let Some(next) = next else {
                return taken;
            };
            let tick = self.0.remove(next);
            taken.push((tick.pos, tick.id));
        }
    }

    /// The ticks of one kind in a chunk, in the order they were asked for.
    fn asked(&self, kind: usize, chunk: ChunkPos) -> Vec<Pending> {
        let mut ticks: Vec<_> = (self.0.iter().copied())
            .filter(|tick| tick.kind == kind && tick.chunk() == chunk)
            .collect();
        ticks.sort_by_key(|tick| tick.order);
        ticks
    }

    fn reload(&mut self, chunk: ChunkPos, queued: bool, now: i64, later: i64) {
        for kind in 0..KINDS.len() {
            let asked = self.asked(kind, chunk);
            self.0
                .retain(|tick| tick.kind != kind || tick.chunk() != chunk);
            let len = asked.len() as i64;
            self.0
                .extend(asked.into_iter().zip(-len..).map(|(tick, order)| {
                    let delay = if queued {
                        tick.due - now
                    } else {
                        tick.delay(now)
                    };
                    Pending {
                        due: now + later + delay,
                        order,
                        ..tick
                    }
                }));
        }
    }
}

fn draw(rng: &mut Rng) -> Vec<Step> {
    // Mostly those that can run.
    let chunk = |rng: &mut Rng| [-2, -1, -1, -1, 0, 0, 0, 1][rng.below(8) as usize];
    // A few places, so that they meet. Some are on either side of an edge.
    let place = |rng: &mut Rng| {
        let across = |rng: &mut Rng| chunk(rng) * 16 + [0, 1, 15][rng.below(3) as usize];
        let y = [-65, -64, -1, 0, 319, 320][rng.below(6) as usize];
        [across(rng), y, across(rng)]
    };
    let delay = |rng: &mut Rng| match rng.below(20) {
        0 => u32::MAX,
        1 => i32::MAX as u32,
        _ => rng.below(6),
    };
    let steps = 5 + rng.below(40);
    (0..steps)
        .map(|_| match rng.below(20) {
            0..11 => Step::Ask {
                kind: usize::from(rng.below(4) == 0),
                at: place(rng),
                id: rng.below(2) as u16,
                delay: delay(rng),
                priority: match rng.below(3) {
                    0 => rng.between(-3, 3) as i8,
                    _ => 0,
                },
            },
            11 => Step::Row {
                at: place(rng),
                id: rng.below(2) as u16,
                delay: rng.below(4),
            },
            12 | 13 => Step::Wait(rng.between(1, 4)),
            14 | 15 => Step::Take(rng.below(2) as usize),
            16 | 17 => Step::Run {
                again: rng.below(4),
            },
            _ => Step::Reload {
                chunk: [(); 2].map(|()| chunk(rng)),
                queued: rng.below(2) == 0,
                later: rng.between(0, 3),
            },
        })
        .collect()
}

fn simpler(step: &Step) -> Vec<Step> {
    match *step {
        Step::Ask {
            kind,
            at,
            id,
            delay,
            priority,
        } => {
            let ask = |delay, priority| Step::Ask {
                kind,
                at,
                id,
                delay,
                priority,
            };
            (smaller(delay.into()).map(|delay| ask(delay as u32, priority)))
                .chain(smaller(priority.into()).map(|priority| ask(delay, priority as i8)))
                .collect()
        }
        Step::Row { at, id, delay } => vec![Step::Ask {
            kind: 0,
            at,
            id,
            delay,
            priority: 0,
        }],
        Step::Wait(time) if time > 1 => vec![Step::Wait(1)],
        Step::Run { again: 1.. } => vec![Step::Run { again: 0 }],
        Step::Reload {
            chunk,
            queued,
            later: 1..,
        } => vec![Step::Reload {
            chunk,
            queued,
            later: 0,
        }],
        _ => Vec::new(),
    }
}

fn block_id(id: u16) -> BlockId {
    [block::STONE, block::REPEATER][usize::from(id)].block()
}

/// Asks both, and puts down what the plain list should get out of it.
fn ask(world: &mut World, plain: &mut Plain, tick: Pending) {
    let inside = (-64..320).contains(&tick.pos.y);
    let delay = (tick.due - world.time) as u32;
    world.schedule_tick(KINDS[tick.kind], tick.pos, tick.id, delay, tick.priority);
    if inside && !plain.has(tick.kind, tick.pos, tick.id) {
        plain.0.push(tick);
    }
}

fn reload(world: &mut World, at: ChunkPos, queued: bool, later: i64) -> Checked {
    let now = world.time;
    let mut chunk = if queued {
        let mut chunk = world.chunks.get(&at).unwrap().clone();
        if let Some(ticks) = &mut chunk.ticks {
            ticks.freeze_at(now);
        }
        chunk
    } else {
        let data = storage::save(at, world.chunks.get(&at).unwrap(), now);
        storage::load(data, glowberry_light::Height::OVERWORLD)?
    };
    world.time += later;
    if let Some(ticks) = &mut chunk.ticks {
        ticks.activate(world.time);
    }
    world.chunks.insert(at, Box::new(chunk));
    Ok(())
}

fn same_saved(world: &World, plain: &Plain) -> Checked {
    let chunks = LOADED.flat_map(|x| LOADED.map(move |z| ChunkPos { x, z }));
    let mut ticking = HashSet::new();
    for at in chunks {
        let mut saved = Compound::new();
        ChunkTicks::save(world.ticks(at), at, world.time, &mut saved);
        for (kind, key) in ["block_ticks", "fluid_ticks"].into_iter().enumerate() {
            let asked = plain.asked(kind, at);
            if !asked.is_empty() {
                ticking.insert(at);
            }
            let want: Vec<_> = (asked.iter())
                .map(|tick| {
                    let name = match KINDS[kind] {
                        Kind::Block => BlockId(tick.id).name(),
                        Kind::Fluid => FluidId(tick.id).name(),
                    };
                    let delay = tick.delay(world.time) as i32;
                    saved_tick(name, tick.pos, delay, tick.priority.into())
                })
                .collect();
            let ours = saved.list(key).unwrap();
            if ours != want {
                return Err(format!("{at:?} saves {ours:?}, not {want:?}"));
            }
        }
    }
    if *world.ticking() != ticking {
        return Err(format!("{:?} tick, not {ticking:?}", world.ticking()));
    }
    Ok(())
}

fn run(world: &mut World, steps: &[Step]) -> Checked {
    for x in LOADED {
        for z in LOADED {
            let chunk = Box::new(Chunk::empty());
            world.chunks.insert(ChunkPos { x, z }, chunk);
        }
    }
    world.ticking.clear();
    world.time = 1000;
    world.next_tick_order = 0;
    let mut plain = Plain::default();
    for (order, &step) in (0..).step_by(100).zip(steps) {
        let now = world.time;
        let pending = |kind, [x, y, z]: [i32; 3], id: u16, delay: u32, priority, order| Pending {
            kind,
            pos: BlockPos::new(x, y, z),
            id: match KINDS[kind] {
                Kind::Block => block_id(id).0,
                Kind::Fluid => {
                    [block::WATER, block::LAVA][usize::from(id)]
                        .data()
                        .fluid
                        .kind()
                        .0
                }
            },
            due: now + i64::from(delay),
            priority,
            order,
        };
        match step {
            Step::Ask {
                kind,
                at,
                id,
                delay,
                priority,
            } => ask(
                world,
                &mut plain,
                pending(kind, at, id, delay, priority, order),
            ),
            Step::Row { at, id, delay } => {
                for i in 0..40 {
                    // Back and forth, so they aren't in order to begin with.
                    let at = [(at[0] & !15) + i * 7 % 16, at[1], (at[2] & !15) + i / 16];
                    let tick = pending(0, at, id, delay, 0, order + i64::from(i));
                    ask(world, &mut plain, tick);
                }
            }
            Step::Wait(time) => world.time += time,
            Step::Take(kind) => {
                let want = plain.take(kind, now);
                let ours = world.due_ticks(KINDS[kind]);
                if ours != want {
                    return Err(format!("{ours:?} came due, not {want:?}"));
                }
            }
            Step::Run { again } => {
                world.begin_block_ticks();
                let want = plain.take(0, now);
                for turn in 0..=want.len() {
                    for &(pos, id) in &want {
                        let coming = want[turn..].contains(&(pos, id));
                        if world.block_tick_runs_now(pos, BlockId(id)) != coming {
                            return Err(format!("{pos:?} on turn {turn}: wanted {coming}"));
                        }
                    }
                    let ours = world.next_block_tick();
                    if ours != want.get(turn).copied() {
                        return Err(format!("turn {turn} was {ours:?} of {want:?}"));
                    }
                    if let Some((pos, id)) = ours
                        && turn < again as usize
                    {
                        let order = order + turn as i64;
                        let tick = Pending {
                            id,
                            ..pending(0, [pos.x, pos.y, pos.z], 0, 0, 0, order)
                        };
                        ask(world, &mut plain, tick);
                    }
                }
            }
            Step::Reload {
                chunk: [x, z],
                queued,
                later,
            } => {
                let at = ChunkPos { x, z };
                reload(world, at, queued, later)?;
                plain.reload(at, queued, now, later);
            }
        }
        same_saved(world, &plain).map_err(|fault| format!("after {step:?}: {fault}"))?;
    }
    Ok(())
}

#[test]
fn pending_ticks_match_a_plain_list() {
    scratch_world("random-ticks", |world| {
        compare(0..250, draw, simpler, |steps| run(world, steps));
    });
}
