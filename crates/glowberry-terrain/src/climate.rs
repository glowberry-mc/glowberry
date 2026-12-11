//! Choosing a biome from a climate.
//!
//! The overworld's parameter list gives each biome entry a box in six
//! climate dimensions plus an offset. A climate picks the entry nearest to
//! it: the squared distance to each box, summed over the dimensions, plus
//! the offset squared.
//!
//! Exact ties are common, and vanilla settles them by the order its search
//! tree visits entries, so this module builds a tree that visits them in the
//! same order. We found the rules by dumping vanilla's tree through
//! `tools/worldgen-harness` and checking candidate rules until a build from
//! the parameter list alone came out identical:
//!
//! - A node over `n` entries splits them into buckets of the largest power
//!   of 19 below `n`. Each dimension is tried as the sort key (the box centre
//!   in that dimension, then the following dimensions in turn), and the one
//!   whose buckets have the smallest total extent wins, earlier dimensions
//!   first on a tie.
//! - The buckets are then ordered by how far their centres are from zero,
//!   again starting at the winning dimension.
//! - A node over 19 entries or fewer holds them directly, nearest to the
//!   origin (summed over the dimensions) first.
//!
//! The search walks children in order and only enters one that could hold
//! something strictly nearer than the best so far, so the first nearest
//! entry wins, unless the previous lookup's answer is just as near: vanilla
//! starts each search from the previous answer.

use std::sync::OnceLock;

mod table {
    include!(concat!(env!("OUT_DIR"), "/biome_parameters.rs"));
}

/// The Nether's parameter list: five biomes over temperature and humidity.
pub mod nether {
    include!(concat!(env!("OUT_DIR"), "/nether_biome_parameters.rs"));
}

pub use table::NAMES;

/// A climate sample: temperature, humidity, continentalness, erosion,
/// depth and weirdness, each quantised to ten-thousandths.
pub type ClimatePoint = [i64; 6];

/// Quantises a climate value as biome parameters are: truncated after
/// scaling by 10,000 in single precision.
#[inline]
pub fn quantise(v: f32) -> i64 {
    (v * 10000.0) as i64
}

const DIMENSIONS: usize = 7;
const CHILDREN: usize = 19;

/// A box over the six climate dimensions and the offset.
#[derive(Clone, Copy, Debug)]
struct Bounds {
    min: [i32; DIMENSIONS],
    max: [i32; DIMENSIONS],
}

impl Bounds {
    fn of(entry: &[i16; 14]) -> Self {
        let mut b = Bounds {
            min: [0; DIMENSIONS],
            max: [0; DIMENSIONS],
        };
        for d in 0..6 {
            b.min[d] = i32::from(entry[d * 2]);
            // Parameter ranges exclude their upper endpoint, including point ranges.
            b.max[d] = i32::from(entry[d * 2 + 1]) - 1;
        }
        b.min[6] = i32::from(entry[12]);
        b.max[6] = i32::from(entry[12]);
        b
    }

    fn union(self, other: Self) -> Self {
        Bounds {
            min: std::array::from_fn(|d| self.min[d].min(other.min[d])),
            max: std::array::from_fn(|d| self.max[d].max(other.max[d])),
        }
    }

    /// Twice the centre in dimension `d`, which keeps it whole.
    fn centre(&self, d: usize) -> i32 {
        self.min[d] + self.max[d]
    }

    fn extent(&self) -> i64 {
        (0..DIMENSIONS)
            .map(|d| i64::from(self.max[d] - self.min[d]))
            .sum()
    }

    /// The squared distance from a target whose offset is zero.
    #[inline]
    fn distance(&self, target: &[i64; DIMENSIONS]) -> i64 {
        let mut total = 0;
        for d in 0..DIMENSIONS {
            let out = (i64::from(self.min[d]) - target[d])
                .max(target[d] - i64::from(self.max[d]))
                .max(0);
            total += out * out;
        }
        total
    }
}

/// The centres from dimension `d` onwards, wrapping, for sorting.
fn centres_from(b: &Bounds, d: usize, f: impl Fn(i32) -> i32) -> [i32; DIMENSIONS] {
    std::array::from_fn(|i| f(b.centre((d + i) % DIMENSIONS)))
}

/// A tree node. Children sit together at `nodes[first..first + count]`; a
/// node with no children is the entry `first`.
#[derive(Clone, Copy, Debug)]
struct Node {
    bounds: Bounds,
    first: u16,
    count: u8,
}

/// The state of [`BiomeSearch::search_ties`]: the nearest distance so far,
/// the first entry found at it, and whether a later one matched it.
struct Ties {
    distance: i64,
    entry: Option<u16>,
    tied: bool,
}

/// A dimension's biome search, built once and shared.
pub struct BiomeSearch {
    nodes: Box<[Node]>,
    entries: &'static [[i16; 14]],
}

/// A node while building, before the tree is laid out flat.
enum Built {
    Entry(u16),
    Inner(Bounds, Vec<Built>),
}

impl BiomeSearch {
    /// The overworld's.
    pub fn get() -> &'static Self {
        static SEARCH: OnceLock<BiomeSearch> = OnceLock::new();
        SEARCH.get_or_init(|| Self::build(table::ENTRIES))
    }

    /// The Nether's. Its entries index [`nether::NAMES`].
    pub fn nether() -> &'static Self {
        static SEARCH: OnceLock<BiomeSearch> = OnceLock::new();
        SEARCH.get_or_init(|| Self::build(nether::ENTRIES))
    }

    fn build(table: &'static [[i16; 14]]) -> Self {
        let entries: Vec<Bounds> = table.iter().map(Bounds::of).collect();
        let all: Vec<u16> = (0..entries.len() as u16).collect();
        let root = Self::group(&entries, all);
        // Lay the tree out breadth first so each node's children are adjacent.
        let mut nodes = vec![Node {
            bounds: Self::bounds_of(&entries, &root),
            first: 0,
            count: 0,
        }];
        let mut queue = std::collections::VecDeque::from([(0, root)]);
        while let Some((at, built)) = queue.pop_front() {
            match built {
                Built::Entry(e) => nodes[at].first = e,
                Built::Inner(_, children) => {
                    nodes[at].first = nodes.len() as u16;
                    nodes[at].count = children.len() as u8;
                    for child in children {
                        queue.push_back((nodes.len(), child));
                        nodes.push(Node {
                            bounds: Self::bounds_of(&entries, &queue.back().unwrap().1),
                            first: 0,
                            count: 0,
                        });
                    }
                }
            }
        }
        Self {
            nodes: nodes.into(),
            entries: table,
        }
    }

    /// The index into the list's names of an entry's biome.
    pub fn entry_biome(&self, entry: u16) -> usize {
        self.entries[usize::from(entry)][13] as usize
    }

    fn bounds_of(entries: &[Bounds], built: &Built) -> Bounds {
        match built {
            Built::Entry(e) => entries[usize::from(*e)],
            Built::Inner(b, _) => *b,
        }
    }

    /// Builds the subtree over `list` in vanilla's order.
    fn group(entries: &[Bounds], mut list: Vec<u16>) -> Built {
        let bounds = |list: &[u16]| {
            list.iter()
                .map(|&e| entries[usize::from(e)])
                .reduce(Bounds::union)
                .unwrap()
        };
        if list.len() == 1 {
            return Built::Entry(list[0]);
        }
        if list.len() <= CHILDREN {
            list.sort_by_key(|&e| {
                let b = &entries[usize::from(e)];
                (0..DIMENSIONS).map(|d| b.centre(d).abs()).sum::<i32>()
            });
            return Built::Inner(bounds(&list), list.into_iter().map(Built::Entry).collect());
        }
        let mut size = 1;
        while size * CHILDREN < list.len() {
            size *= CHILDREN;
        }
        let mut best: Option<(i64, usize, Vec<u16>)> = None;
        for d in 0..DIMENSIONS {
            let mut sorted = list.clone();
            sorted.sort_by_key(|&e| centres_from(&entries[usize::from(e)], d, |c| c));
            let cost = sorted.chunks(size).map(|c| bounds(c).extent()).sum();
            if best.as_ref().is_none_or(|b| cost < b.0) {
                best = Some((cost, d, sorted));
            }
        }
        let (_, d, sorted) = best.unwrap();
        let mut children: Vec<Built> = sorted
            .chunks(size)
            .map(|c| Self::group(entries, c.to_vec()))
            .collect();
        children.sort_by_cached_key(|c| centres_from(&Self::bounds_of(entries, c), d, i32::abs));
        Built::Inner(bounds(&list), children)
    }

    /// The index of the nearest entry in the parameter table. `last` is the
    /// previous answer, which wins ties as it does in vanilla; it is updated.
    pub fn nearest_entry(&self, climate: &ClimatePoint, last: &mut Option<u16>) -> usize {
        let mut target = [0; DIMENSIONS];
        target[..6].copy_from_slice(climate);
        let mut best = match *last {
            Some(e) => {
                let b = Bounds::of(&self.entries[usize::from(e)]);
                (b.distance(&target), e)
            }
            None => (i64::MAX, 0),
        };
        // The previous entry wins ties, and zero is already the closest
        // possible distance.
        if best.0 != 0 {
            self.search(0, &target, &mut best);
        }
        *last = Some(best.1);
        usize::from(best.1)
    }

    fn search(&self, node: usize, target: &[i64; DIMENSIONS], best: &mut (i64, u16)) {
        let n = self.nodes[node];
        for child in usize::from(n.first)..usize::from(n.first) + usize::from(n.count) {
            let c = self.nodes[child];
            let d = c.bounds.distance(target);
            if d < best.0 {
                if c.count == 0 {
                    *best = (d, c.first);
                } else {
                    self.search(child, target, best);
                }
                if best.0 == 0 {
                    return;
                }
            }
        }
    }

    /// The nearest entry when nothing was looked up before, and whether
    /// another entry is just as near, so a previous answer could change it.
    /// `hint` is any entry, ideally a near one: it only bounds the search.
    pub fn nearest_alone(&self, climate: &ClimatePoint, hint: u16) -> (u16, bool) {
        let mut target = [0; DIMENSIONS];
        target[..6].copy_from_slice(climate);
        let bound = Bounds::of(&self.entries[usize::from(hint)]).distance(&target);
        let mut best = Ties {
            distance: bound,
            entry: None,
            tied: false,
        };
        self.search_ties(0, &target, &mut best);
        (best.entry.expect("the hint is in the tree"), best.tied)
    }

    /// As [`Self::search`] from nothing, but also entering nodes only as
    /// near as the best, to notice a tie. The first nearest entry in tree
    /// order still wins, as the strict search finds it first. Starting from
    /// a bound rather than nothing is safe, as nodes at the bound are entered.
    fn search_ties(&self, node: usize, target: &[i64; DIMENSIONS], best: &mut Ties) {
        let n = self.nodes[node];
        for child in usize::from(n.first)..usize::from(n.first) + usize::from(n.count) {
            let c = self.nodes[child];
            let d = c.bounds.distance(target);
            if d > best.distance || (d == best.distance && best.tied) {
                continue;
            }
            if c.count > 0 {
                self.search_ties(child, target, best);
            } else if d < best.distance || best.entry.is_none() {
                *best = Ties {
                    distance: d,
                    entry: Some(c.first),
                    tied: false,
                };
            } else {
                best.tied = true;
            }
            if best.tied && best.distance == 0 {
                return;
            }
        }
    }

    /// The index into [`NAMES`] of an entry's biome.
    pub fn biome_of(entry: u16) -> usize {
        table::ENTRIES[usize::from(entry)][13] as usize
    }

    /// The index into [`NAMES`] of the biome for a climate. See
    /// [`Self::nearest_entry`] for `last`.
    pub fn biome_index(&self, climate: &ClimatePoint, last: &mut Option<u16>) -> usize {
        self.entries[self.nearest_entry(climate, last)][13] as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without a previous answer, the search finds the first entry, in tree
    /// order, of those a full scan finds nearest, and notices when there is
    /// more than one.
    #[test]
    fn search_finds_the_nearest_entry() {
        let search = BiomeSearch::get();
        let entries: Vec<Bounds> = table::ENTRIES.iter().map(Bounds::of).collect();
        let mut state = 12345u64;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((state >> 33) % 30000) as i64 - 15000
        };
        for _ in 0..2000 {
            let climate: ClimatePoint = std::array::from_fn(|_| next());
            let mut target = [0; DIMENSIONS];
            target[..6].copy_from_slice(&climate);
            let nearest = entries.iter().map(|b| b.distance(&target)).min().unwrap();
            let found = search.nearest_entry(&climate, &mut None);
            let hint = (next() + 15000) as u16 % entries.len() as u16;
            assert_eq!(entries[found].distance(&target), nearest, "{climate:?}");
            let at_nearest = entries
                .iter()
                .filter(|b| b.distance(&target) == nearest)
                .count();
            assert_eq!(
                search.nearest_alone(&climate, hint),
                (found as u16, at_nearest > 1),
                "{climate:?}"
            );
        }
    }
}
