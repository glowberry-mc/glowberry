//! Shared by the build script for tie ranks and the runtime fallback search.

pub(super) const DIMENSIONS: usize = 7;
pub(super) const CHILDREN: usize = 19;

/// A box over the six climate dimensions and the offset.
#[derive(Clone, Copy, Debug)]
pub(super) struct Bounds {
    pub(super) min: [i16; DIMENSIONS],
    pub(super) max: [i16; DIMENSIONS],
}

impl Bounds {
    pub(super) fn of(entry: &[i16; 14]) -> Self {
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
}

/// The centres from dimension `d` onwards, wrapping, for sorting.
fn centres_from(b: &Bounds, d: usize, f: impl Fn(i32) -> i32) -> [i32; DIMENSIONS] {
    std::array::from_fn(|i| f(b.centre((d + i) % DIMENSIONS)))
}

/// A node while building, before the tree is laid out flat.
pub(super) enum Built {
    Entry(u16),
    Inner(Bounds, Vec<Built>),
}

impl Built {
    pub(super) fn new(entries: &[Bounds]) -> Self {
        let count = u16::try_from(entries.len()).expect("biome entries fit in u16");
        Self::group(entries, (0..count).collect())
    }

    pub(super) fn bounds(&self, entries: &[Bounds]) -> Bounds {
        match self {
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
        children.sort_by_cached_key(|c| centres_from(&c.bounds(entries), d, i32::abs));
        Built::Inner(bounds(&list), children)
    }
}
