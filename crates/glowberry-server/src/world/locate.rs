//! Searches behind `/locate biome` and `/locate structure`, and the layouts
//! behind `/place`. A worldgen worker does the looking and the game thread
//! polls for the answer.

use std::{
    sync::mpsc::{Receiver, Sender, TryRecvError, channel},
    task::Poll,
};

use glowberry_data::villagers::MapTarget;
use glowberry_protocol::packets::block::BlockPos;
use glowberry_structures::{Piece, command::Plan};

use super::{Request, World, generation::Staged, maps};

/// Blocks between the columns sampled, and between the samples in one.
const STEP: i32 = 32;
const RISE: i32 = 64;
/// How many squares of columns to look through: 6400 blocks.
const RINGS: i32 = 6400 / STEP;
/// Columns a worker samples before it lets the chunks waiting go first.
const SLICE: usize = 4096;

/// Reads the biome of a quart cell as the generator would place it.
pub(super) type Sampler<'a> = Box<dyn FnMut([i32; 3]) -> u16 + 'a>;

/// A biome and the block it was found at.
pub(crate) type Found = ([i32; 3], u16);

pub(super) struct BiomeSearch {
    from: [i32; 3],
    /// The heights to sample, the nearest to the start first.
    heights: Vec<i32>,
    wanted: Vec<u16>,
    ring: i32,
    reply: Sender<Option<Found>>,
}

impl BiomeSearch {
    /// Looks through a slice of the squares. Gives the search back if there
    /// is more to do, so chunks queued meanwhile don't wait for all of it.
    pub fn run(mut self, generator: &dyn Staged) -> Option<Self> {
        let possible = generator.biomes();
        self.wanted.retain(|biome| possible.contains(biome));
        let mut found = None;
        if !self.wanted.is_empty() {
            let mut sample = generator.sampler();
            let mut columns = 0;
            while found.is_none() && self.ring <= RINGS {
                if columns > SLICE {
                    drop(sample);
                    return Some(self);
                }
                found = self.search_ring(&mut sample);
                columns += 8 * self.ring as usize;
                self.ring += 1;
            }
        }
        // The game may have stopped asking.
        let _ = self.reply.send(found);
        None
    }

    fn search_ring(&self, sample: &mut Sampler<'_>) -> Option<Found> {
        let [from_x, _, from_z] = self.from;
        ring(self.ring).find_map(|[dx, dz]| {
            // Vanilla wraps round too, for a search from the last integer.
            let x = from_x.wrapping_add(dx * STEP);
            let z = from_z.wrapping_add(dz * STEP);
            self.heights.iter().find_map(|&y| {
                let biome = sample([x >> 2, y >> 2, z >> 2]);
                self.wanted.contains(&biome).then_some(([x, y, z], biome))
            })
        })
    }

    /// Answers for a world whose every block has the same biome.
    pub fn uniform(self, biome: u16) {
        let [x, _, z] = self.from;
        let found = self
            .wanted
            .contains(&biome)
            .then_some(([x, self.heights[0], z], biome));
        let _ = self.reply.send(found);
    }
}

/// The columns of a square `radius` steps out, in the order vanilla looks:
/// south along the east side, then on round, ending at the north-east corner.
fn ring(radius: i32) -> impl Iterator<Item = [i32; 2]> {
    let centre = (radius == 0).then_some([0, 0]);
    let sides = (0..4).flat_map(move |side| {
        (1..=2 * radius).map(move |step| match side {
            0 => [radius, step - radius],
            1 => [radius - step, radius],
            2 => [-radius, radius - step],
            _ => [step - radius, -radius],
        })
    });
    centre.into_iter().chain(sides)
}

/// The heights a column is sampled at: `y`, then alternately above and
/// below it.
fn heights(y: i32, min: i32, max: i32) -> Vec<i32> {
    let y = y.clamp(min, max);
    let mut heights = vec![y];
    for step in 1.. {
        let [above, below] = [y + step * RISE, y - step * RISE];
        if above > max && below < min {
            return heights;
        }
        heights.extend(
            [above, below]
                .into_iter()
                .filter(|y| (min..=max).contains(y)),
        );
    }
    unreachable!("a world has a top and a bottom")
}

/// A structure to work out for `/place`, and who asked for it.
pub(super) struct Layout {
    plan: Plan,
    seed: i64,
    reply: Sender<Option<Vec<Piece>>>,
}

impl Layout {
    pub fn run(self, lay_out: impl FnOnce(&Plan, i64) -> Option<Vec<Piece>>) {
        // The game may have stopped asking.
        let _ = self.reply.send(lay_out(&self.plan, self.seed));
    }
}

impl World {
    /// Lays out a structure on the ground this world would generate.
    pub(crate) fn lay_out(&self, plan: Plan) -> Receiver<Option<Vec<Piece>>> {
        let (reply, result) = channel();
        let seed = self.seed();
        self.io.send(Request::MapWork(maps::Work::Structure(Layout {
            plan,
            seed,
            reply,
        })));
        result
    }

    /// Looks for the nearest of `wanted`, by registry id.
    pub(crate) fn search_biome(&self, from: [i32; 3], wanted: Vec<u16>) -> Receiver<Option<Found>> {
        let (reply, result) = channel();
        self.io
            .send(Request::MapWork(maps::Work::Biome(BiomeSearch {
                from,
                heights: heights(from[1], self.min_y() + 1, self.max_y() + 1),
                wanted,
                ring: 0,
                reply,
            })));
        result
    }

    /// Looks for the nearest start of `structures`, or `None` where the
    /// world has no structures to find.
    pub(crate) fn search_start(
        &self,
        from: BlockPos,
        structures: &'static [&'static str],
    ) -> Option<maps::Search> {
        let target = MapTarget {
            structures,
            decoration: "",
            radius: 100,
            zoom: 0,
            skip_known: false,
        };
        (self.staged.is_some() && self.state().generate_structures)
            .then(|| self.search_map(from, target))
    }
}

/// What a worker has answered, or `None` if it went away.
pub(crate) fn poll<T>(result: &Receiver<Option<T>>) -> Poll<Option<T>> {
    match result.try_recv() {
        Ok(found) => Poll::Ready(found),
        Err(TryRecvError::Empty) => Poll::Pending,
        Err(TryRecvError::Disconnected) => Poll::Ready(None),
    }
}

#[cfg(test)]
mod tests;
