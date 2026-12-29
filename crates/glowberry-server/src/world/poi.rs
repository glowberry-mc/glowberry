//! `/locate poi`. Vanilla keeps an index of these blocks beside the chunks.
//! Glowberry looks through the chunks themselves: loaded ones on the game
//! thread, and saved ones on the IO thread, the nearest chunks first.

use std::{
    collections::VecDeque,
    sync::mpsc::{Receiver, Sender},
    task::Poll,
};

use glowberry_data::{
    BlockState, StaticRegistry, TagKey,
    property::{PART, Part},
    tags,
};
use glowberry_protocol::packets::block::BlockPos;

use super::{
    Request, World,
    chunk::{Chunk, ChunkPos, Section},
    locate,
};
use crate::entity::mob::villager::profession_at;

pub(crate) const REGISTRY: &str = "minecraft:point_of_interest_type";
/// How far away a point can be, measured in all three axes.
const RANGE: i64 = 256;
/// Loaded chunks looked through in a tick, and saved ones in a request.
const LOADED: usize = 128;
const SAVED: usize = 16;

/// The kinds asked for, one bit for each registry id.
#[derive(Clone, Copy)]
pub(crate) struct Kinds {
    wanted: u32,
    beds: &'static [u16],
    rods: &'static [u16],
}

impl Kinds {
    pub fn new(ids: impl IntoIterator<Item = u16>) -> Self {
        let [beds, rods] = TagKey::snapshot([tags::block::BEDS, tags::block::LIGHTNING_RODS]);
        Self {
            wanted: ids.into_iter().fold(0, |bits, id| bits | 1 << id),
            beds,
            rods,
        }
    }

    fn contains(self, id: u16) -> bool {
        self.wanted & 1 << id != 0
    }

    /// The kind of point a block is, by registry id.
    fn kind(self, state: BlockState) -> Option<u16> {
        let block = state.block();
        let name = block.name();
        let kind = match name {
            "minecraft:bell" => "minecraft:meeting",
            "minecraft:beehive"
            | "minecraft:bee_nest"
            | "minecraft:lodestone"
            | "minecraft:nether_portal" => name,
            "minecraft:test_instance_block" => "minecraft:test_instance",
            _ if self.beds.binary_search(&block.0).is_ok() => {
                (state.get(PART) == Some(Part::Head)).then_some("minecraft:home")?
            }
            _ if self.rods.binary_search(&block.0).is_ok() => "minecraft:lightning_rod",
            _ => profession_at(name)?,
        };
        let id = StaticRegistry::get(REGISTRY)?.id_of(kind)?;
        u16::try_from(id).ok()
    }
}

/// A point and how it ranks: by distance, then in the order vanilla would
/// come across it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Point {
    distance: i64,
    /// The chunk's z and x, then the section.
    section: [i32; 3],
    pub kind: u16,
    /// The hash bucket the section's set of this kind holds it in.
    bucket: u32,
    order: u16,
    pub at: [i32; 3],
}

/// The nearest point of these kinds in a chunk.
fn nearest(chunk: &Chunk, pos: ChunkPos, from: BlockPos, kinds: Kinds) -> Option<Point> {
    let bottom = chunk.min_y();
    let sections = chunk.sections.iter().enumerate();
    sections
        .filter_map(|(index, section)| {
            nearest_in(
                section,
                [pos.x * 16, bottom + index as i32 * 16, pos.z * 16],
                from,
                kinds,
            )
        })
        .min()
}

fn nearest_in(section: &Section, corner: [i32; 3], from: BlockPos, kinds: Kinds) -> Option<Point> {
    let wanted = |state| kinds.kind(state).filter(|&id| kinds.contains(id));
    if !section.blocks.any_state(|state| wanted(state).is_some()) {
        return None;
    }
    let mut points = Vec::new();
    // Neighbouring blocks are usually alike.
    let mut last = (section.blocks.get(0), wanted(section.blocks.get(0)));
    for index in 0..4096 {
        let state = section.blocks.get(index);
        if state != last.0 {
            last = (state, wanted(state));
        }
        let Some(kind) = last.1 else { continue };
        let local = [index & 15, index >> 8, index >> 4 & 15];
        let at: [i32; 3] = std::array::from_fn(|axis| corner[axis] + local[axis] as i32);
        let distance = [from.x, from.y, from.z]
            .into_iter()
            .zip(at)
            .map(|(from, at)| (i64::from(from) - i64::from(at)).pow(2))
            .sum();
        points.push(Point {
            distance,
            section: [corner[2], corner[0], corner[1]],
            kind,
            bucket: hash(at),
            order: index as u16,
            at,
        });
    }
    // The sets double in size as they fill past three quarters.
    let mut counts = [0usize; 32];
    points.iter().for_each(|p| counts[usize::from(p.kind)] += 1);
    points
        .into_iter()
        .filter(|point| point.distance <= RANGE * RANGE)
        .map(|mut point| {
            let mut size = 16;
            while counts[usize::from(point.kind)] * 4 > size * 3 {
                size *= 2;
            }
            point.bucket &= size as u32 - 1;
            point
        })
        .min()
}

/// Spreads a block position over a Java hash set's buckets.
fn hash([x, y, z]: [i32; 3]) -> u32 {
    let hash = y
        .wrapping_add(z.wrapping_mul(31))
        .wrapping_mul(31)
        .wrapping_add(x) as u32;
    hash ^ hash >> 16
}

/// Least squared horizontal distance to any block in the chunk.
fn min_distance(from: BlockPos, pos: ChunkPos) -> i64 {
    // A search can start where the chunks around it are out of an i32.
    let axis = |from: i32, chunk: i32| {
        let (from, corner) = (i64::from(from), i64::from(chunk) * 16);
        (from - from.clamp(corner, corner + 15)).pow(2)
    };
    axis(from.x, pos.x) + axis(from.z, pos.z)
}

/// Saved chunks in increasing order of minimum distance.
pub(super) struct Batch {
    pub chunks: Vec<ChunkPos>,
    from: BlockPos,
    kinds: Kinds,
    reply: Sender<Option<Point>>,
}

impl Batch {
    pub fn run(self, mut read: impl FnMut(ChunkPos) -> Option<Box<Chunk>>) {
        let mut found: Option<Point> = None;
        for pos in self.chunks {
            // An equally distant point can still win on section order.
            if found.is_some_and(|best| min_distance(self.from, pos) > best.distance) {
                break;
            }
            let Some(chunk) = read(pos) else { continue };
            let point = nearest(&chunk, pos, self.from, self.kinds);
            found = found.into_iter().chain(point).min();
        }
        // The game may have stopped asking.
        let _ = self.reply.send(found);
    }
}

pub(crate) struct Search {
    from: BlockPos,
    kinds: Kinds,
    /// Chunks still to look in and the least distance to a block of theirs.
    chunks: VecDeque<(i64, ChunkPos)>,
    best: Option<Point>,
    /// A batch the IO thread has, and its size.
    reading: Option<(Receiver<Option<Point>>, usize)>,
}

impl Search {
    pub fn new(from: BlockPos, kinds: Kinds) -> Self {
        let centre = ChunkPos::of_block(from);
        let reach = (RANGE / 16) as i32;
        let mut chunks: Vec<_> = (-reach..=reach)
            .flat_map(|dz| (-reach..=reach).map(move |dx| (dx, dz)))
            .map(|(dx, dz)| {
                let pos = ChunkPos {
                    x: centre.x + dx,
                    z: centre.z + dz,
                };
                (min_distance(from, pos), pos)
            })
            .filter(|&(distance, _)| distance <= RANGE * RANGE)
            .collect();
        chunks.sort_unstable_by_key(|&(distance, pos)| (distance, pos.z, pos.x));
        Self {
            from,
            kinds,
            chunks: chunks.into(),
            best: None,
            reading: None,
        }
    }

    fn merge(&mut self, point: Option<Point>) {
        self.best = self.best.into_iter().chain(point).min();
    }

    /// Saved chunks asked for and not yet looked through.
    pub fn reading(&self) -> usize {
        self.reading.as_ref().map_or(0, |&(_, chunks)| chunks)
    }

    /// `reads` is how many more saved chunks may be asked for.
    pub fn poll(&mut self, world: &World, reads: &mut usize) -> Poll<Option<Point>> {
        if let Some((reading, chunks)) = &self.reading {
            let Poll::Ready(point) = locate::poll(reading) else {
                return Poll::Pending;
            };
            *reads += chunks;
            self.reading = None;
            self.merge(point);
        }
        let mut saved = Vec::new();
        for _ in 0..LOADED {
            let next = self.chunks.front();
            let next = next
                .filter(|(distance, _)| self.best.is_none_or(|best| *distance <= best.distance));
            let Some(&(_, pos)) = next else {
                self.chunks.clear();
                break;
            };
            if let Some(chunk) = world.loaded(pos) {
                self.merge(nearest(chunk, pos, self.from, self.kinds));
            } else if saved.len() < SAVED.min(*reads) {
                saved.push(pos);
            } else {
                break;
            }
            self.chunks.pop_front();
        }
        if !saved.is_empty() {
            let count = saved.len();
            *reads -= count;
            let (reply, result) = std::sync::mpsc::channel();
            world.io.send(Request::FindPoints(Batch {
                chunks: saved,
                from: self.from,
                kinds: self.kinds,
                reply,
            }));
            self.reading = Some((result, count));
            return Poll::Pending;
        }
        if self.chunks.is_empty() {
            Poll::Ready(self.best)
        } else {
            Poll::Pending
        }
    }
}

#[cfg(test)]
mod tests;
