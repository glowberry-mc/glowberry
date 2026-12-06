//! Choosing a biome from a climate.
//!
//! The overworld's parameter list gives each biome entry a box in six
//! climate dimensions plus an offset. A climate picks the entry nearest to
//! it: the squared distance to each box, summed over the dimensions, plus
//! the offset squared. Out of the vanilla answers we checked, an exact tie
//! went to the entry listed first (see `tie_break`).
//!
//! The search is a bounding volume hierarchy over the entries, built by
//! halving along whichever dimension is widest. Searching remembers no
//! state, so lookups give the same answer in any order and on any thread.

mod table {
    include!(concat!(env!("OUT_DIR"), "/biome_parameters.rs"));
}

pub use table::NAMES;

/// A climate sample: temperature, humidity, continentalness, erosion,
/// depth and weirdness, each quantised to ten-thousandths.

/// Quantises a climate value as biome parameters are: truncated after
/// scaling by 10,000 in single precision.
#[inline]
pub fn quantise(v: f32) -> i64 {
    (v * 10000.0) as i64
}

#[derive(Clone, Copy, Debug)]
struct Bounds {
    min: [i64; 7],
    max: [i64; 7],
}

impl Bounds {
    fn of(entry: &[i16; 14]) -> Self {
        let mut b = Bounds {
            min: [0; 7],
            max: [0; 7],
        };
        for d in 0..6 {
            b.min[d] = i64::from(entry[d * 2]);
            b.max[d] = i64::from(entry[d * 2 + 1]);
        }
        b.min[6] = i64::from(entry[12]);
        b.max[6] = i64::from(entry[12]);
        b
    }

    fn union(self, other: Self) -> Self {
        let mut b = self;
        for d in 0..7 {
            b.min[d] = b.min[d].min(other.min[d]);
            b.max[d] = b.max[d].max(other.max[d]);
        }
        b
    }

    /// The squared distance from a climate, whose offset is always zero.
    #[inline]
    fn distance(&self, target: &[i64; 7]) -> i64 {
        let mut total = 0;
        for d in 0..7 {
            let out = (self.min[d] - target[d]).max(target[d] - self.max[d]).max(0);
            total += out * out;
        }
        total
    }
}

/// A node of the hierarchy: either children `[first, first + count)` in
/// `nodes`, or entries `[first, first + count)` in `order`.
#[derive(Clone, Copy, Debug)]
struct Node {
    bounds: Bounds,
    first: u32,
    count: u16,
    leaf: bool,
}

/// The overworld's biome search.
pub struct BiomeSearch {
    nodes: Vec<Node>,
    /// Entry indices, grouped by leaf.
    order: Vec<u16>,
    entries: Vec<Bounds>,
}

const LEAF_SIZE: usize = 8;

impl Default for BiomeSearch {
    fn default() -> Self {
        Self::new()
    }
}

impl BiomeSearch {
    pub fn new() -> Self {
        let entries: Vec<Bounds> = table::ENTRIES.iter().map(Bounds::of).collect();
        let mut order: Vec<u16> = (0..entries.len() as u16).collect();
        let mut nodes = vec![Node {
            bounds: entries[0],
            first: 0,
            count: 0,
            leaf: false,
        }];
        Self::split(&entries, &mut order, 0, entries.len(), &mut nodes, 0);
        Self {
            nodes,
            order,
            entries,
        }
    }

    /// Fills `nodes[at]` with the entries `order[start..end]`, splitting
    /// them in two along the widest dimension of their centres until each
    /// leaf is small.
    fn split(
        entries: &[Bounds],
        order: &mut [u16],
        start: usize,
        end: usize,
        nodes: &mut Vec<Node>,
        at: usize,
    ) {
        let bounds = order[start..end]
            .iter()
            .map(|&i| entries[usize::from(i)])
            .reduce(Bounds::union)
            .unwrap();
        if end - start <= LEAF_SIZE {
            nodes[at] = Node {
                bounds,
                first: start as u32,
                count: (end - start) as u16,
                leaf: true,
            };
            return;
        }
        let centre = |i: u16, d: usize| entries[usize::from(i)].min[d] + entries[usize::from(i)].max[d];
        let widest = (0..7)
            .max_by_key(|&d| {
                let (lo, hi) = order[start..end]
                    .iter()
                    .fold((i64::MAX, i64::MIN), |(lo, hi), &i| {
                        (lo.min(centre(i, d)), hi.max(centre(i, d)))
                    });
                hi - lo
            })
            .unwrap();
        order[start..end].sort_by_key(|&i| (centre(i, widest), i));
        let middle = (start + end) / 2;
        let first = nodes.len();
        nodes.push(nodes[at]);
        nodes.push(nodes[at]);
        nodes[at] = Node {
            bounds,
            first: first as u32,
            count: 2,
            leaf: false,
        };
        Self::split(entries, order, start, middle, nodes, first);
        Self::split(entries, order, middle, end, nodes, first + 1);
    }

    /// The index of the nearest entry in [`table::ENTRIES`].
        let mut target = [0; 7];
        target[..6].copy_from_slice(climate);
        let mut best = (i64::MAX, usize::MAX);
        self.search(0, &target, &mut best);
        best.1
    }

    fn search(&self, node: usize, target: &[i64; 7], best: &mut (i64, usize)) {
        let n = self.nodes[node];
        if n.leaf {
            for &i in &self.order[n.first as usize..n.first as usize + usize::from(n.count)] {
                let i = usize::from(i);
                let d = self.entries[i].distance(target);
                if d < best.0 || (d == best.0 && tie_break(i, best.1)) {
                    *best = (d, i);
                }
            }
            return;
        }
        let (a, b) = (n.first as usize, n.first as usize + 1);
        let (da, db) = (
            self.nodes[a].bounds.distance(target),
            self.nodes[b].bounds.distance(target),
        );
        let (near, far, df) = if da <= db { (a, b, db) } else { (b, a, da) };
        if da.min(db) <= best.0 {
            self.search(near, target, best);
        }
        if df <= best.0 {
            self.search(far, target, best);
        }
    }

    /// The biome name for a climate.
        NAMES[table::ENTRIES[self.nearest_entry(climate)][13] as usize]
    }

    /// The index into [`NAMES`] of the biome for a climate.
        table::ENTRIES[self.nearest_entry(climate)][13] as usize
    }
}

/// Whether entry `candidate` beats `current` at the same distance.
#[inline]
fn tie_break(candidate: usize, current: usize) -> bool {
    candidate < current
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hierarchy finds what a scan of every entry finds.
    #[test]
    fn search_matches_a_full_scan() {
        let search = BiomeSearch::new();
        let mut state = 12345u64;
        let mut next = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((state >> 33) % 30000) as i64 - 15000
        };
        for _ in 0..5000 {
            let mut target = [0; 7];
            target[..6].copy_from_slice(&climate);
            let scan = (0..search.entries.len())
                .min_by_key(|&i| (search.entries[i].distance(&target), i))
                .unwrap();
            assert_eq!(search.nearest_entry(&climate), scan, "{climate:?}");
        }
    }
}
