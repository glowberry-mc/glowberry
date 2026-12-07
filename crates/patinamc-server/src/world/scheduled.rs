//! Per-chunk pending ticks, saved as delays relative to the current game time.
//! Only chunks with pending work appear in the world index.

use std::{cmp::Reverse, collections::BinaryHeap};

use patinamc_data::{BlockId, FluidId};
use patinamc_nbt::{Compound, Tag};
use patinamc_protocol::packets::block::BlockPos;

use crate::block_entity::LocalPos;

use super::{World, chunk::ChunkPos};

#[derive(Clone, Copy)]
pub enum Kind {
    Block = 0,
    Fluid = 1,
}

impl Kind {
    const ALL: [Self; 2] = [Self::Block, Self::Fluid];

    fn key(self) -> &'static str {
        match self {
            Self::Block => "block_ticks",
            Self::Fluid => "fluid_ticks",
        }
    }

    fn id(self, name: &str) -> Option<u16> {
        match self {
            Self::Block => BlockId::from_name(name).map(|id| id.0),
            Self::Fluid => FluidId::from_name(name).map(|id| id.0),
        }
    }

    fn name(self, id: u16) -> &'static str {
        match self {
            Self::Block => BlockId(id).name(),
            Self::Fluid => FluidId(id).name(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Tick {
    due: i64,
    priority: i8,
    order: i64,
    pos: LocalPos,
    id: u16,
}

#[derive(Clone, Default)]
pub struct ChunkTicks {
    queues: [Vec<Tick>; 2],
    /// Relative delays until the chunk is installed on the game thread.
    live: bool,
}

impl ChunkTicks {
    fn insert(&mut self, kind: Kind, tick: Tick) -> bool {
        let queue = &mut self.queues[kind as usize];
        if queue
            .iter()
            .any(|other| other.pos == tick.pos && other.id == tick.id)
        {
            return false;
        }
        // Keep the earliest at the end for cheap removal. Most queues are
        // small enough that scanning for duplicates saves a separate index.
        let index = queue.partition_point(|other| other > &tick);
        queue.insert(index, tick);
        true
    }

    pub fn generated(ticks: &mut Option<Box<Self>>, kind: Kind, pos: LocalPos, id: u16) {
        let ticks = ticks.get_or_insert_with(Box::default);
        debug_assert!(!ticks.live);
        let order = ticks.queues[kind as usize].len() as i64;
        ticks.insert(
            kind,
            Tick {
                due: 0,
                priority: 0,
                order,
                pos,
                id,
            },
        );
    }

    pub fn activate(&mut self, now: i64) {
        debug_assert!(!self.live);
        for queue in &mut self.queues {
            let length = queue.len() as i64;
            for tick in queue {
                tick.due = now.saturating_add(tick.due);
                // Saved work precedes newly scheduled work at equal priority.
                tick.order -= length;
            }
        }
        self.live = true;
    }

    /// Mirrors writing to disk when IO serves a chunk from its write queue.
    pub(super) fn freeze_at(&mut self, now: i64) {
        if !self.live {
            return;
        }
        for queue in &mut self.queues {
            queue.sort_unstable_by_key(|tick| tick.order);
            for (order, tick) in queue.iter_mut().enumerate() {
                tick.due = tick.due.saturating_sub(now);
                tick.order = order as i64;
            }
            queue.sort_unstable_by_key(|tick| Reverse(*tick));
        }
        self.live = false;
    }

    fn is_empty(&self) -> bool {
        self.queues.iter().all(Vec::is_empty)
    }

    fn next(&self, kind: Kind) -> Option<&Tick> {
        self.queues[kind as usize].last()
    }

    pub fn load(at: ChunkPos, extra: &mut Compound) -> Option<Box<Self>> {
        let mut result = None;
        for kind in Kind::ALL {
            let Some(list) = extra.remove(kind.key()).and_then(Tag::into_list) else {
                continue;
            };
            let mut unrecognised = Vec::new();
            for entry in Vec::from(list) {
                let parse = || {
                    let entry = entry.as_compound()?;
                    let pos = BlockPos::new(entry.int("x")?, entry.int("y")?, entry.int("z")?);
                    Some((
                        pos,
                        Tick {
                            due: i64::from(entry.int("t")?),
                            priority: entry.int("p")?.clamp(-3, 3) as i8,
                            order: 0,
                            pos: LocalPos::from_block(pos)?,
                            id: kind.id(entry.str("i")?)?,
                        },
                    ))
                };
                if let Some((pos, mut tick)) = parse() {
                    if ChunkPos::of_block(pos) == at {
                        let ticks = result.get_or_insert_with(|| Box::new(Self::default()));
                        tick.order = ticks.queues[kind as usize].len() as i64;
                        ticks.insert(kind, tick);
                    }
                } else {
                    unrecognised.push(entry);
                }
            }
            if !unrecognised.is_empty() {
                extra.insert(kind.key(), Tag::list(unrecognised));
            }
        }
        result
    }

    pub fn save(ticks: Option<&Self>, at: ChunkPos, now: i64, extra: &mut Compound) {
        for kind in Kind::ALL {
            let mut entries = extra
                .remove(kind.key())
                .and_then(Tag::into_list)
                .map_or_else(Vec::new, Vec::from);
            if let Some(ticks) = ticks {
                let now = if ticks.live { now } else { 0 };
                let mut sorted: Vec<_> = ticks.queues[kind as usize].iter().collect();
                sorted.sort_unstable_by_key(|tick| tick.order);
                entries.extend(sorted.into_iter().map(|tick| {
                    let pos = tick.pos.world_pos(at);
                    Tag::from(
                        Compound::new()
                            .with("i", kind.name(tick.id))
                            .with("x", pos.x)
                            .with("y", pos.y)
                            .with("z", pos.z)
                            .with(
                                "t",
                                tick.due
                                    .saturating_sub(now)
                                    .clamp(i64::from(i32::MIN), i64::from(i32::MAX))
                                    as i32,
                            )
                            .with("p", i32::from(tick.priority)),
                    )
                }));
            }
            extra.insert(kind.key(), Tag::list(entries));
        }
    }
}

/// The head of a chunk's due queue. Among chunks with due work, priority
/// and insertion order decide which head runs first, even when overdue.
fn ready(
    ticks: &ChunkTicks,
    kind: Kind,
    now: i64,
    at: ChunkPos,
) -> Option<Reverse<(i8, i64, i32, i32)>> {
    let tick = ticks.next(kind)?;
    (tick.due <= now).then_some(Reverse((tick.priority, tick.order, at.x, at.z)))
}

impl World {
    pub fn schedule_block_tick(&mut self, pos: BlockPos, block: BlockId, delay: u32) {
        self.schedule_tick(Kind::Block, pos, block.0, delay);
    }

    pub(super) fn schedule_tick(&mut self, kind: Kind, pos: BlockPos, id: u16, delay: u32) {
        let Some(local) = LocalPos::from_block(pos) else {
            return;
        };
        let at = ChunkPos::of_block(pos);
        let Some(chunk) = self.chunks.get_mut(&at) else {
            return;
        };
        let ticks = chunk.ticks.get_or_insert_with(|| {
            Box::new(ChunkTicks {
                live: true,
                ..ChunkTicks::default()
            })
        });
        let tick = Tick {
            pos: local,
            id,
            due: self.time.saturating_add(i64::from(delay)),
            priority: 0,
            order: self.next_tick_order,
        };
        if ticks.insert(kind, tick) {
            self.next_tick_order += 1;
            self.ticking.insert(at);
            chunk.dirty = true;
        }
    }

    /// Takes a phase's work before it runs, so ticks scheduled by those
    /// callbacks are picked up during the next pass of this phase.
    pub fn due_ticks(&mut self, kind: Kind) -> Vec<(BlockPos, u16)> {
        const MAX_TICKS: usize = 65_536;
        let now = self.time;
        let mut heads: BinaryHeap<_> = self
            .ticking
            .iter()
            .filter_map(|&at| {
                let ticks = self.chunks.get(&at)?.ticks.as_deref()?;
                let head = ready(ticks, kind, now, at)?;
                // PatinaMC loads only the player's view. Keep due work pending
                // until its one-chunk neighbourhood is present, as at a vanilla
                // ticking boundary. The flow search never reaches further.
                (-1..=1)
                    .all(|dz| {
                        (-1..=1).all(|dx| {
                            self.chunks.contains_key(&ChunkPos {
                                x: at.x + dx,
                                z: at.z + dz,
                            })
                        })
                    })
                    .then_some(head)
            })
            .collect();

        let mut due = Vec::new();
        while due.len() < MAX_TICKS {
            let Some(Reverse((_, _, x, z))) = heads.pop() else {
                break;
            };
            let at = ChunkPos { x, z };
            let chunk = self.chunks.get_mut(&at).expect("indexed chunk");
            let ticks = chunk.ticks.as_mut().expect("indexed queue");
            let tick = ticks.queues[kind as usize].pop().expect("due tick");
            due.push((tick.pos.world_pos(at), tick.id));
            chunk.dirty = true;
            if let Some(head) = ready(ticks, kind, now, at) {
                heads.push(head);
            } else if ticks.is_empty() {
                chunk.ticks = None;
                self.ticking.remove(&at);
            }
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use patinamc_data::block;

    use super::*;
    use crate::world::{chunk::Chunk, storage, tests::scratch_world};

    fn saved_tick(name: &str, pos: BlockPos, delay: i32, priority: i32) -> Tag {
        Compound::new()
            .with("i", name)
            .with("x", pos.x)
            .with("y", pos.y)
            .with("z", pos.z)
            .with("t", delay)
            .with("p", priority)
            .into()
    }

    #[test]
    fn vanilla_tick_delays_and_priority_survive_the_write_queue() {
        scratch_world("scheduled-save", |world| {
            let at = ChunkPos { x: 0, z: 0 };
            let stone = block::STONE.block();
            let water = block::WATER.data().fluid.kind().0;
            let west = BlockPos::new(4, 0, 4);
            let centre = BlockPos::new(5, 0, 4);
            let east = BlockPos::new(6, 0, 4);
            let mut data = storage::save(at, &Chunk::empty(), 80);
            data.extra.insert(
                "block_ticks",
                Tag::list(vec![
                    saved_tick(stone.name(), west, 8, 0),
                    saved_tick(stone.name(), centre, 8, -2),
                ]),
            );
            data.extra.insert(
                "fluid_ticks",
                Tag::list(vec![
                    saved_tick("minecraft:water", east, 12, 0),
                    saved_tick("mod:custom_fluid", centre, 7, 0),
                ]),
            );

            let mut chunk = storage::load(data).unwrap();
            chunk.ticks.as_mut().unwrap().activate(100);
            world.time = 105;
            world.chunks.insert(at, chunk);
            world.ticking.insert(at);

            // A duplicate request leaves the earlier request and its priority alone.
            world.schedule_block_tick(centre, stone, 0);
            assert!(world.due_ticks(Kind::Block).is_empty());

            let queued = world.chunks.get_mut(&at).unwrap();
            let nbt = storage::save(at, queued, 105);
            assert_eq!(
                nbt.extra.list("block_ticks").unwrap(),
                &[
                    saved_tick(stone.name(), west, 3, 0),
                    saved_tick(stone.name(), centre, 3, -2),
                ]
            );
            assert_eq!(
                nbt.extra.list("fluid_ticks").unwrap(),
                &[
                    saved_tick("mod:custom_fluid", centre, 7, 0),
                    saved_tick("minecraft:water", east, 7, 0),
                ]
            );

            // The same chunk can be requested before it reaches the region file.
            let pending = queued.ticks.as_mut().unwrap();
            pending.freeze_at(105);
            pending.activate(200);
            world.time = 202;
            assert!(world.due_ticks(Kind::Block).is_empty());
            world.time = 203;
            assert_eq!(
                world.due_ticks(Kind::Block),
                [(centre, stone.0), (west, stone.0)]
            );
            assert!(world.due_ticks(Kind::Fluid).is_empty());
            world.time = 207;
            assert_eq!(world.due_ticks(Kind::Fluid), [(east, water)]);
            assert!(world.chunks[&at].ticks.is_none());
        });
    }
}
