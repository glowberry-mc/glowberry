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
    min: [i16; DIMENSIONS],
    max: [i16; DIMENSIONS],
}

impl Bounds {
    fn of(entry: &[i16; 14]) -> Self {
        let mut b = Bounds {
            min: [0; DIMENSIONS],
            max: [0; DIMENSIONS],
        };
        for d in 0..6 {
            b.min[d] = entry[d * 2];
            // Parameter ranges exclude their upper endpoint, including point ranges.
            b.max[d] = entry[d * 2 + 1]
                .checked_sub(1)
                .expect("biome parameter upper bound fits in i16");
        }
        b.min[6] = entry[12];
        b.max[6] = entry[12];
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
        i32::from(self.min[d]) + i32::from(self.max[d])
    }

    fn extent(&self) -> i64 {
        (0..DIMENSIONS)
            .map(|d| i64::from(self.max[d]) - i64::from(self.min[d]))
            .sum()
    }

    /// The squared distance from a target whose offset is zero.
    #[inline(always)]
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

/// Six dimensions without depth: temperature, humidity, continentalness,
/// erosion, weirdness and offset.
const COLUMN_DIMS: usize = 6;
const MAX_BANDS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Bounds6 {
    min: [i16; COLUMN_DIMS],
    max: [i16; COLUMN_DIMS],
}

impl Bounds6 {
    fn from_bounds(b: &Bounds) -> Self {
        Self {
            min: [b.min[0], b.min[1], b.min[2], b.min[3], b.min[5], b.min[6]],
            max: [b.max[0], b.max[1], b.max[2], b.max[3], b.max[5], b.max[6]],
        }
    }

    fn union(self, other: Self) -> Self {
        Self {
            min: std::array::from_fn(|d| self.min[d].min(other.min[d])),
            max: std::array::from_fn(|d| self.max[d].max(other.max[d])),
        }
    }

    fn centre(&self, d: usize) -> i32 {
        i32::from(self.min[d]) + i32::from(self.max[d])
    }

    fn extent(&self) -> i64 {
        (0..COLUMN_DIMS)
            .map(|d| i64::from(self.max[d]) - i64::from(self.min[d]))
            .sum()
    }

    #[inline(always)]
    fn overlaps(&self, other: &Self) -> bool {
        (0..COLUMN_DIMS).all(|d| self.min[d] <= other.max[d] && other.min[d] <= self.max[d])
    }

    #[inline(always)]
    fn distance(&self, target: &[i64; COLUMN_DIMS]) -> i64 {
        let mut total = 0;
        for d in 0..COLUMN_DIMS {
            let out = (i64::from(self.min[d]) - target[d])
                .max(target[d] - i64::from(self.max[d]))
                .max(0);
            total += out * out;
        }
        total
    }
}

#[derive(Clone, Copy, Debug)]
struct Node6 {
    bounds: Bounds6,
    first: u16,
    count: u8,
}

#[derive(Clone, Copy, Debug)]
struct BandHit {
    band: u8,
    tied: bool,
    entry: u16,
    rank: u16,
}

#[derive(Clone, Copy, Debug)]
struct SmallEntry {
    bounds: Bounds6,
    band: u8,
    entry: u16,
    rank: u16,
}

/// Depth-factored index for fast per-column lookups: a column fixes the five
/// horizontal climate parameters and only varies `depth` with `y`.
struct ColumnIndex {
    bands: [(i16, i16); MAX_BANDS],
    band_count: u8,
    /// Bitmask of bands stored in the 6D tree (all others are in `small`).
    large_mask: u8,
    small: Box<[SmallEntry]>,
    nodes: Box<[Node6]>,
    boxes: Box<[Bounds6]>,
    /// Range in `hits` for each unique 6D box.
    hit_starts: Box<[u16]>,
    hits: Box<[BandHit]>,
    /// Whether another unique 6D box intersects this one.
    has_overlap: Box<[bool]>,
}

#[derive(Clone, Copy, Debug)]
struct ColumnBand {
    depth_min: i16,
    depth_max: i16,
    d5: i64,
    entry: u16,
    rank: u16,
    tied: bool,
}

/// Pre-solved 5D distances for one `(qx, qz)` column, answering any `depth`
/// in four integer additions with exact vanilla tie-breaking.
#[derive(Clone, Copy, Debug)]
pub struct ColumnClimate {
    bands: [ColumnBand; MAX_BANDS],
    count: u8,
}

impl ColumnClimate {
    #[inline(always)]
    fn depth_dist(min: i16, max: i16, depth: i64) -> i64 {
        let out = (i64::from(min) - depth).max(depth - i64::from(max)).max(0);
        out * out
    }

    #[inline]
    fn best_for_depth(&self, depth: i64) -> (i64, u16, bool) {
        let mut best_dist = i64::MAX;
        let mut best_rank = u16::MAX;
        let mut best_entry = 0u16;
        let mut best_tied = false;
        let mut winners = 0u8;
        for b in &self.bands[..usize::from(self.count)] {
            if b.d5 == i64::MAX {
                continue;
            }
            let d = b.d5 + Self::depth_dist(b.depth_min, b.depth_max, depth);
            if d < best_dist {
                best_dist = d;
                best_rank = b.rank;
                best_entry = b.entry;
                best_tied = b.tied;
                winners = 1;
            } else if d == best_dist {
                winners += 1;
                if b.rank < best_rank {
                    best_rank = b.rank;
                    best_entry = b.entry;
                }
            }
        }
        (best_dist, best_entry, winners > 1 || best_tied)
    }

    /// Exact match for [`BiomeSearch::nearest_entry`] at `climate`, whose
    /// five non-depth coordinates must match this column.
    #[inline]
    pub fn nearest_entry(
        &self,
        search: &BiomeSearch,
        climate: &ClimatePoint,
        last: &mut Option<u16>,
    ) -> usize {
        let (best_dist, winner, _) = self.best_for_depth(climate[4]);
        if let Some(prev) = *last {
            let mut target = [0; DIMENSIONS];
            target[..6].copy_from_slice(climate);
            let b = Bounds::of(&search.entries[usize::from(prev)]);
            if b.distance(&target) == best_dist {
                return usize::from(prev);
            }
        }
        *last = Some(winner);
        usize::from(winner)
    }

    /// Exact match for [`BiomeSearch::nearest_alone`] at `depth`.
    #[inline]
    pub fn nearest_alone(&self, depth: i64) -> (u16, bool) {
        let (_, entry, tied) = self.best_for_depth(depth);
        (entry, tied)
    }

    /// Whether any depth band in this column could ever select a biome
    /// accepted by `f` (when called with no tie-breaking `last` entry).
    #[inline]
    pub fn any_possible_biome(
        &self,
        search: &BiomeSearch,
        mut f: impl FnMut(usize) -> bool,
    ) -> bool {
        self.bands[..usize::from(self.count)]
            .iter()
            .any(|b| b.d5 != i64::MAX && f(search.entry_biome(b.entry)))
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
    entries: &'static [[i16; 14]],
    index: Index,
}

// The column index also answers single-point queries. Once it has the
// tree's traversal ranks for ties there is no need to retain both trees.
enum Index {
    Tree(Box<[Node]>),
    Columns(ColumnIndex),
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

    /// A validated pack list has at most 64 rows. Use the ordinary
    /// tie-breaking tree directly, without building a column index.
    pub fn pack(entries: &'static [[i16; 14]]) -> Self {
        let bounds = entries.iter().map(Bounds::of).collect::<Vec<_>>();
        Self {
            entries,
            index: Index::Tree(Self::tree(&bounds)),
        }
    }

    fn build(table: &'static [[i16; 14]]) -> Self {
        let entries: Vec<Bounds> = table.iter().map(Bounds::of).collect();
        let nodes = Self::tree(&entries);
        let mut tree_rank = vec![0u16; entries.len()];
        Self::assign_ranks(&nodes, 0, &mut tree_rank, &mut 0);
        let index = match ColumnIndex::build(&entries, &tree_rank) {
            Some(columns) => Index::Columns(columns),
            None => Index::Tree(nodes),
        };
        Self {
            entries: table,
            index,
        }
    }

    fn tree(entries: &[Bounds]) -> Box<[Node]> {
        let all: Vec<u16> = (0..entries.len() as u16).collect();
        let root = Self::group(entries, all);
        // Lay the tree out breadth first so each node's children are adjacent.
        let mut nodes = vec![Node {
            bounds: Self::bounds_of(entries, &root),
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
                            bounds: Self::bounds_of(entries, &queue.back().unwrap().1),
                            first: 0,
                            count: 0,
                        });
                    }
                }
            }
        }
        nodes.into()
    }

    fn assign_ranks(nodes: &[Node], node: usize, ranks: &mut [u16], next: &mut u16) {
        let n = nodes[node];
        if n.count == 0 {
            ranks[usize::from(n.first)] = *next;
            *next += 1;
            return;
        }
        for child in usize::from(n.first)..usize::from(n.first) + usize::from(n.count) {
            Self::assign_ranks(nodes, child, ranks, next);
        }
    }

    /// Pre-solves the five non-depth dimensions for a column, when the table's
    /// entries fall into a small number of depth bands. `hint` carries the last
    /// matched 6D box between nearby columns.
    #[inline]
    pub fn column(&self, c5: [i64; 5], hint: &mut Option<u16>) -> Option<ColumnClimate> {
        match &self.index {
            Index::Columns(index) => Some(index.solve(c5, hint)),
            Index::Tree(_) => None,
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
        let nodes = match &self.index {
            Index::Tree(nodes) => nodes,
            Index::Columns(index) => {
                let c5 = [0, 1, 2, 3, 5].map(|i| climate[i]);
                return index
                    .solve(c5, &mut None)
                    .nearest_entry(self, climate, last);
            }
        };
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
            Self::search(nodes, 0, &target, &mut best);
        }
        *last = Some(best.1);
        usize::from(best.1)
    }

    fn search(nodes: &[Node], node: usize, target: &[i64; DIMENSIONS], best: &mut (i64, u16)) {
        let n = nodes[node];
        for child in usize::from(n.first)..usize::from(n.first) + usize::from(n.count) {
            let c = nodes[child];
            let d = c.bounds.distance(target);
            if d < best.0 {
                if c.count == 0 {
                    *best = (d, c.first);
                } else {
                    Self::search(nodes, child, target, best);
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
        let nodes = match &self.index {
            Index::Tree(nodes) => nodes,
            Index::Columns(index) => {
                let c5 = [0, 1, 2, 3, 5].map(|i| climate[i]);
                return index.solve(c5, &mut None).nearest_alone(climate[4]);
            }
        };
        let mut target = [0; DIMENSIONS];
        target[..6].copy_from_slice(climate);
        let bound = Bounds::of(&self.entries[usize::from(hint)]).distance(&target);
        let mut best = Ties {
            distance: bound,
            entry: None,
            tied: false,
        };
        Self::search_ties(nodes, 0, &target, &mut best);
        (best.entry.expect("the hint is in the tree"), best.tied)
    }

    /// As [`Self::search`] from nothing, but also entering nodes only as
    /// near as the best, to notice a tie. The first nearest entry in tree
    /// order still wins, as the strict search finds it first. Starting from
    /// a bound rather than nothing is safe, as nodes at the bound are entered.
    fn search_ties(nodes: &[Node], node: usize, target: &[i64; DIMENSIONS], best: &mut Ties) {
        let n = nodes[node];
        for child in usize::from(n.first)..usize::from(n.first) + usize::from(n.count) {
            let c = nodes[child];
            let d = c.bounds.distance(target);
            if d > best.distance || (d == best.distance && best.tied) {
                continue;
            }
            if c.count > 0 {
                Self::search_ties(nodes, child, target, best);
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

    /// The index into [`NAMES`] of the biome for a climate. See
    /// [`Self::nearest_entry`] for `last`.
    pub fn biome_index(&self, climate: &ClimatePoint, last: &mut Option<u16>) -> usize {
        self.entries[self.nearest_entry(climate, last)][13] as usize
    }
}

enum Built6 {
    Box(u16),
    Inner(Bounds6, Vec<Built6>),
}

fn centres6_from(b: &Bounds6, d: usize, f: impl Fn(i32) -> i32) -> [i32; COLUMN_DIMS] {
    std::array::from_fn(|i| f(b.centre((d + i) % COLUMN_DIMS)))
}

impl ColumnIndex {
    fn build(entries: &[Bounds], tree_rank: &[u16]) -> Option<Self> {
        let mut band_defs: Vec<(i16, i16)> = Vec::new();
        let mut band_counts = [0usize; MAX_BANDS];
        let mut entry_band = Vec::with_capacity(entries.len());
        for b in entries {
            let key = (b.min[4], b.max[4]);
            let idx = match band_defs.iter().position(|&k| k == key) {
                Some(i) => i,
                None => {
                    if band_defs.len() == MAX_BANDS {
                        return None;
                    }
                    band_defs.push(key);
                    band_defs.len() - 1
                }
            };
            band_counts[idx] += 1;
            entry_band.push(idx as u8);
        }

        let mut bands = [(0i16, 0i16); MAX_BANDS];
        for (slot, &def) in bands.iter_mut().zip(&band_defs) {
            *slot = def;
        }
        let mut large_mask = 0u8;
        let mut small = Vec::new();
        let mut box_map: std::collections::HashMap<Bounds6, u16> = std::collections::HashMap::new();
        let mut boxes: Vec<Bounds6> = Vec::new();
        let mut per_box_hits: Vec<Vec<BandHit>> = Vec::new();

        for (entry_idx, b) in entries.iter().enumerate() {
            let band = entry_band[entry_idx];
            let b6 = Bounds6::from_bounds(b);
            let entry = entry_idx as u16;
            let rank = tree_rank[entry_idx];
            if band_counts[usize::from(band)] <= 16 {
                small.push(SmallEntry {
                    bounds: b6,
                    band,
                    entry,
                    rank,
                });
            } else {
                large_mask |= 1u8 << band;
                let box_id = *box_map.entry(b6).or_insert_with(|| {
                    let id = boxes.len() as u16;
                    boxes.push(b6);
                    per_box_hits.push(Vec::new());
                    id
                });
                let hits = &mut per_box_hits[usize::from(box_id)];
                if let Some(existing) = hits.iter_mut().find(|h| h.band == band) {
                    existing.tied = true;
                    if rank < existing.rank {
                        existing.entry = entry;
                        existing.rank = rank;
                    }
                } else {
                    hits.push(BandHit {
                        band,
                        tied: false,
                        entry,
                        rank,
                    });
                }
            }
        }

        let mut hit_starts = Vec::with_capacity(boxes.len() + 1);
        let mut hits = Vec::new();
        for group in per_box_hits {
            hit_starts.push(hits.len() as u16);
            hits.extend(group);
        }
        hit_starts.push(hits.len() as u16);

        let nodes: Box<[Node6]> = if boxes.is_empty() {
            Box::new([])
        } else {
            let all: Vec<u16> = (0..boxes.len() as u16).collect();
            let root = Self::group(&boxes, all);
            let mut nodes = vec![Node6 {
                bounds: Self::bounds_of(&boxes, &root),
                first: 0,
                count: 0,
            }];
            let mut queue = std::collections::VecDeque::from([(0, root)]);
            while let Some((at, built)) = queue.pop_front() {
                match built {
                    Built6::Box(id) => nodes[at].first = id,
                    Built6::Inner(_, children) => {
                        nodes[at].first = nodes.len() as u16;
                        nodes[at].count = children.len() as u8;
                        for child in children {
                            let bounds = Self::bounds_of(&boxes, &child);
                            queue.push_back((nodes.len(), child));
                            nodes.push(Node6 {
                                bounds,
                                first: 0,
                                count: 0,
                            });
                        }
                    }
                }
            }
            nodes.into()
        };

        let mut has_overlap = vec![false; boxes.len()].into_boxed_slice();
        if !nodes.is_empty() {
            for (idx, b) in boxes.iter().enumerate() {
                let start = usize::from(hit_starts[idx]);
                let end = usize::from(hit_starts[idx + 1]);
                let mut mask = 0u8;
                for h in &hits[start..end] {
                    mask |= 1u8 << h.band;
                }
                // Only boxes covering all large bands can take the O(1) hint path.
                if mask != large_mask || Self::tree_overlaps_other(&nodes, 0, b, idx as u16) {
                    has_overlap[idx] = true;
                }
            }
        }

        Some(Self {
            bands,
            band_count: band_defs.len() as u8,
            large_mask,
            small: small.into(),
            nodes,
            boxes: boxes.into(),
            hit_starts: hit_starts.into(),
            hits: hits.into(),
            has_overlap,
        })
    }

    fn tree_overlaps_other(nodes: &[Node6], node: usize, target: &Bounds6, self_id: u16) -> bool {
        let n = nodes[node];
        if !n.bounds.overlaps(target) {
            return false;
        }
        if n.count == 0 {
            return n.first != self_id;
        }
        for child in usize::from(n.first)..usize::from(n.first) + usize::from(n.count) {
            if Self::tree_overlaps_other(nodes, child, target, self_id) {
                return true;
            }
        }
        false
    }

    fn bounds_of(boxes: &[Bounds6], built: &Built6) -> Bounds6 {
        match built {
            Built6::Box(id) => boxes[usize::from(*id)],
            Built6::Inner(b, _) => *b,
        }
    }

    fn group(boxes: &[Bounds6], mut list: Vec<u16>) -> Built6 {
        let union = |list: &[u16]| {
            list.iter()
                .map(|&id| boxes[usize::from(id)])
                .reduce(Bounds6::union)
                .unwrap()
        };
        if list.len() == 1 {
            return Built6::Box(list[0]);
        }
        if list.len() <= CHILDREN {
            list.sort_by_key(|&id| {
                let b = &boxes[usize::from(id)];
                (0..COLUMN_DIMS).map(|d| b.centre(d).abs()).sum::<i32>()
            });
            return Built6::Inner(union(&list), list.into_iter().map(Built6::Box).collect());
        }
        let mut size = 1;
        while size * CHILDREN < list.len() {
            size *= CHILDREN;
        }
        let mut best: Option<(i64, usize, Vec<u16>)> = None;
        for d in 0..COLUMN_DIMS {
            let mut sorted = list.clone();
            sorted.sort_by_key(|&id| centres6_from(&boxes[usize::from(id)], d, |c| c));
            let cost = sorted.chunks(size).map(|c| union(c).extent()).sum();
            if best.as_ref().is_none_or(|b| cost < b.0) {
                best = Some((cost, d, sorted));
            }
        }
        let (_, d, sorted) = best.unwrap();
        let mut children: Vec<Built6> = sorted
            .chunks(size)
            .map(|c| Self::group(boxes, c.to_vec()))
            .collect();
        children.sort_by_cached_key(|c| centres6_from(&Self::bounds_of(boxes, c), d, i32::abs));
        Built6::Inner(union(&list), children)
    }

    #[inline]
    fn solve(&self, c5: [i64; 5], hint: &mut Option<u16>) -> ColumnClimate {
        let target = [c5[0], c5[1], c5[2], c5[3], c5[4], 0];
        let mut bands = [ColumnBand {
            depth_min: 0,
            depth_max: 0,
            d5: i64::MAX,
            entry: 0,
            rank: u16::MAX,
            tied: false,
        }; MAX_BANDS];
        for (slot, &(min, max)) in bands
            .iter_mut()
            .zip(&self.bands[..usize::from(self.band_count)])
        {
            slot.depth_min = min;
            slot.depth_max = max;
        }

        for entry in &self.small {
            let d = entry.bounds.distance(&target);
            let b = &mut bands[usize::from(entry.band)];
            if d < b.d5 {
                b.d5 = d;
                b.entry = entry.entry;
                b.rank = entry.rank;
                b.tied = false;
            } else if d == b.d5 {
                b.tied = true;
                if entry.rank < b.rank {
                    b.entry = entry.entry;
                    b.rank = entry.rank;
                }
            }
        }

        if !self.nodes.is_empty() {
            let mut prune = i64::MAX;
            if let Some(h) = *hint {
                let idx = usize::from(h);
                let d = self.boxes[idx].distance(&target);
                if d == 0 && !self.has_overlap[idx] {
                    let start = usize::from(self.hit_starts[idx]);
                    let end = usize::from(self.hit_starts[idx + 1]);
                    for hit in &self.hits[start..end] {
                        let b = &mut bands[usize::from(hit.band)];
                        b.d5 = 0;
                        b.entry = hit.entry;
                        b.rank = hit.rank;
                        b.tied = hit.tied;
                    }
                    return ColumnClimate {
                        bands,
                        count: self.band_count,
                    };
                }
                // Only use the hint to tighten the bound when it covers every large band.
                let start = usize::from(self.hit_starts[idx]);
                let end = usize::from(self.hit_starts[idx + 1]);
                let mut mask = 0u8;
                for hit in &self.hits[start..end] {
                    mask |= 1u8 << hit.band;
                }
                if mask == self.large_mask {
                    prune = d;
                }
            }
            let mut matched = *hint;
            self.search6(0, &target, &mut bands, &mut prune, &mut matched);
            *hint = matched;
        }

        ColumnClimate {
            bands,
            count: self.band_count,
        }
    }

    fn search6(
        &self,
        node: usize,
        target: &[i64; COLUMN_DIMS],
        bands: &mut [ColumnBand; MAX_BANDS],
        prune: &mut i64,
        matched: &mut Option<u16>,
    ) {
        let n = self.nodes[node];
        for child in usize::from(n.first)..usize::from(n.first) + usize::from(n.count) {
            let c = self.nodes[child];
            let d = c.bounds.distance(target);
            if d > *prune {
                continue;
            }
            if c.count > 0 {
                self.search6(child, target, bands, prune, matched);
            } else {
                let idx = usize::from(c.first);
                let start = usize::from(self.hit_starts[idx]);
                let end = usize::from(self.hit_starts[idx + 1]);
                for hit in &self.hits[start..end] {
                    let b = &mut bands[usize::from(hit.band)];
                    if d < b.d5 {
                        b.d5 = d;
                        b.entry = hit.entry;
                        b.rank = hit.rank;
                        b.tied = hit.tied;
                        *matched = Some(c.first);
                    } else if d == b.d5 {
                        b.tied = true;
                        if hit.rank < b.rank {
                            b.entry = hit.entry;
                            b.rank = hit.rank;
                        }
                    }
                }
                let mut worst = 0i64;
                for (band_idx, b) in bands[..usize::from(self.band_count)].iter().enumerate() {
                    if self.large_mask & (1u8 << band_idx) != 0 {
                        worst = worst.max(b.d5);
                    }
                }
                if worst < *prune {
                    *prune = worst;
                }
            }
        }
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

    #[test]
    fn column_matches_tree_searches() {
        let search = BiomeSearch::get();
        let entries: Vec<_> = table::ENTRIES.iter().map(Bounds::of).collect();
        let tree = BiomeSearch {
            entries: table::ENTRIES,
            index: Index::Tree(BiomeSearch::tree(&entries)),
        };
        let mut state = 987654321u64;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((state >> 33) % 26000) as i64 - 13000
        };
        let mut box_hint = None;
        let mut last_ref = None;
        let mut last_col = None;
        for i in 0..500 {
            // Mix random columns with exact boundary values to exercise ties.
            let c5 = if i % 4 == 0 {
                let e = &table::ENTRIES[(i * 13) % table::ENTRIES.len()];
                [
                    i64::from(e[0]),
                    i64::from(e[2]),
                    i64::from(e[4]),
                    i64::from(e[6]),
                    i64::from(e[10]),
                ]
            } else {
                std::array::from_fn(|_| next())
            };
            let col = search
                .column(c5, &mut box_hint)
                .expect("overworld column index");
            for depth in [
                -15000, -100, 0, 1, 1000, 2000, 5000, 9000, 9500, 10000, 10500, 11000, 15000,
            ] {
                let climate = [c5[0], c5[1], c5[2], c5[3], depth, c5[4]];
                let expected_entry = tree.nearest_entry(&climate, &mut last_ref);
                let actual_entry = col.nearest_entry(search, &climate, &mut last_col);
                assert_eq!(actual_entry, expected_entry, "nearest_entry {climate:?}");
                assert_eq!(last_col, last_ref);

                let expected_alone = tree.nearest_alone(&climate, expected_entry as u16);
                let actual_alone = col.nearest_alone(depth);
                assert_eq!(actual_alone, expected_alone, "nearest_alone {climate:?}");
            }
        }
    }
}
