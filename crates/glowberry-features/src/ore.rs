//! Ore veins: a string of overlapping blobs along a short random segment,
//! replacing whatever each target accepts.
//!
//! Matched against the probe's `place` traces (draw order, which columns
//! it checks first, which blocks it changes).

use std::f32::consts::PI;

use glowberry_data::BlockState;
use serde_json::Value;

use crate::{
    block::{self, Blocks, Direction},
    decoration::{FeatureWorld, Heightmap},
    random::FeatureRandom,
    trig,
};

/// What an ore target replaces.
#[derive(Clone, Debug)]
enum Rule {
    Always,
    Block(Blocks),
    Tag(Blocks),
    State(BlockState),
    Height { min: i32, max: i32 },
    All(Box<[Rule]>),
    Any(Box<[Rule]>),
    Not(Box<Rule>),
    Unsupported,
}

impl Rule {
    fn parse(json: &Value) -> Self {
        let list = |key: &str| {
            json[key]
                .as_array()
                .expect("rules")
                .iter()
                .map(Self::parse)
                .collect()
        };
        match json["predicate_type"].as_str().expect("a rule type") {
            "minecraft:always_true" => Self::Always,
            "minecraft:block_match" => Self::Block(Blocks::parse(&json["block"])),
            "minecraft:tag_match" => Self::Tag(Blocks::tag(json["tag"].as_str().unwrap())),
            "minecraft:blockstate_match" => Self::State(block::state(&json["block_state"])),
            "minecraft:height_match" => Self::Height {
                min: json["min_inclusive"].as_i64().unwrap() as i32,
                max: json["max_inclusive"].as_i64().unwrap() as i32,
            },
            "minecraft:all_of" => Self::All(list("rules")),
            "minecraft:any_of" => Self::Any(list("rules")),
            "minecraft:not" => Self::Not(Box::new(Self::parse(&json["rule"]))),
            _ => Self::Unsupported,
        }
    }

    fn test(&self, state: BlockState, y: i32) -> bool {
        match self {
            Self::Always => true,
            Self::Block(blocks) | Self::Tag(blocks) => blocks.contains(state),
            Self::State(wanted) => state == *wanted,
            Self::Height { min, max } => (*min..=*max).contains(&y),
            Self::All(rules) => rules.iter().all(|r| r.test(state, y)),
            Self::Any(rules) => rules.iter().any(|r| r.test(state, y)),
            Self::Not(rule) => !rule.test(state, y),
            Self::Unsupported => false,
        }
    }
}

#[derive(Debug)]
pub struct Ore {
    size: i32,
    /// The chance a block that would touch air is left out.
    discard_on_air: f32,
    targets: Box<[(Rule, BlockState)]>,
    /// Single blocks scattered about the origin in place of a vein.
    scattered: bool,
}

/// One of the balls a vein is made of.
#[derive(Clone, Copy)]
struct Blob {
    centre: [f64; 3],
    radius: f64,
}

/// Inline storage for one axis's squared offsets inside [`Blob::mark`],
/// avoiding heap allocation for all vanilla ore ball diameters (<= 10).
struct SmallAxis {
    inline: [f64; 16],
    len: usize,
    overflow: Vec<f64>,
}

impl Default for SmallAxis {
    fn default() -> Self {
        Self {
            inline: [0.0; 16],
            len: 0,
            overflow: Vec::new(),
        }
    }
}

impl SmallAxis {
    fn fill(&mut self, low: i32, high: i32, middle: f64, radius: f64) {
        let count = (high - low + 1).max(0) as usize;
        if count <= self.inline.len() {
            self.len = count;
            for (slot, cell) in self.inline[..count].iter_mut().zip(low..=high) {
                let off = (f64::from(cell) + 0.5 - middle) / radius;
                *slot = off * off;
            }
        } else {
            self.len = usize::MAX;
            self.overflow.clear();
            self.overflow.extend((low..=high).map(|cell| {
                let off = (f64::from(cell) + 0.5 - middle) / radius;
                off * off
            }));
        }
    }

    fn as_slice(&self) -> &[f64] {
        if self.len == usize::MAX {
            &self.overflow
        } else {
            &self.inline[..self.len]
        }
    }
}

/// Inline bitset for [`Ore::fill`], avoiding heap allocation for every vanilla
/// ore size (up to size 64 = 148 words).
#[allow(clippy::large_enum_variant)]
enum BitBuf {
    Stack([u64; 160], usize),
    Heap(Vec<u64>),
}

impl BitBuf {
    fn zeroed(words: usize) -> Self {
        if words <= 160 {
            Self::Stack([0; 160], words)
        } else {
            Self::Heap(vec![0; words])
        }
    }

    fn as_slice(&self) -> &[u64] {
        match self {
            Self::Stack(buf, len) => &buf[..*len],
            Self::Heap(vec) => vec,
        }
    }

    fn as_mut_slice(&mut self) -> &mut [u64] {
        match self {
            Self::Stack(buf, len) => &mut buf[..*len],
            Self::Heap(vec) => vec,
        }
    }
}

impl Blob {
    /// Sets the bit of every block whose middle is inside the ball, through
    /// `mark`. A block's offset from the centre is taken in radii on each
    /// axis, squared and added up x, y, z; each axis's squares are worked
    /// out once per ball into `squares`, so the sum for a block is the same
    /// to the last bit as working it out afresh for every block.
    fn mark(&self, squares: &mut [SmallAxis; 3], mut mark: impl FnMut([i32; 3])) {
        let mut lows = [0; 3];
        for (axis, squares) in squares.iter_mut().enumerate() {
            let (middle, r) = (self.centre[axis], self.radius);
            let (low, high) = ((middle - r).floor() as i32, (middle + r).floor() as i32);
            lows[axis] = low;
            squares.fill(low, high, middle, r);
        }
        // Rounded addition never decreases, so a row whose x and y part
        // already reaches 1 holds nothing, and the blocks a row holds are
        // one run along z.
        let xs = squares[0].as_slice();
        let ys = squares[1].as_slice();
        let zs = squares[2].as_slice();
        for (x, dx) in (lows[0]..).zip(xs) {
            for (y, dy) in (lows[1]..).zip(ys) {
                let flat = dx + dy;
                if flat >= 1.0 {
                    continue;
                }
                let mut entered = false;
                for (z, dz) in (lows[2]..).zip(zs) {
                    if flat + dz < 1.0 {
                        mark([x, y, z]);
                        entered = true;
                    } else if entered {
                        break;
                    }
                }
            }
        }
    }

    /// Column-bitmask fast path for [`Self::mark`] when `height <= 16`: sets
    /// `1u16 << (y - low[1])` across each contiguous `z` run without per-voxel
    /// linear-index arithmetic, updating the active `x`/`z` bounding box.
    #[allow(clippy::too_many_arguments)]
    fn mark_columns(
        &self,
        squares: &mut [SmallAxis; 3],
        low: [i32; 3],
        width: usize,
        min_y: i32,
        max_y: i32,
        cols: &mut [u16],
        x_bounds: &mut (usize, usize),
        z_bounds: &mut (usize, usize),
    ) {
        let mut lows = [0; 3];
        for (axis, squares) in squares.iter_mut().enumerate() {
            let (middle, r) = (self.centre[axis], self.radius);
            let (lo, hi) = ((middle - r).floor() as i32, (middle + r).floor() as i32);
            lows[axis] = lo;
            squares.fill(lo, hi, middle, r);
        }
        let xs = squares[0].as_slice();
        let ys = squares[1].as_slice();
        let zs = squares[2].as_slice();
        let lz0 = (lows[2] - low[2]) as usize;
        for (ix, &dx) in xs.iter().enumerate() {
            let lx = (lows[0] - low[0]) as usize + ix;
            let row_cols = &mut cols[lx * width..(lx + 1) * width];
            let mut row_hit = false;
            for (iy, &dy) in ys.iter().enumerate() {
                let y = lows[1] + iy as i32;
                if y < min_y || y > max_y {
                    continue;
                }
                let flat = dx + dy;
                if flat >= 1.0 {
                    continue;
                }
                // `zs` is unimodal (convex squared distance along z), so the
                // matching entries form one contiguous range `start..end`.
                let mut start = 0;
                while start < zs.len() && flat + zs[start] >= 1.0 {
                    start += 1;
                }
                if start == zs.len() {
                    continue;
                }
                let mut end = start + 1;
                while end < zs.len() && flat + zs[end] < 1.0 {
                    end += 1;
                }
                let y_bit = 1u16 << (y - low[1]);
                let first_z = lz0 + start;
                let last_z = lz0 + end - 1;
                for cell in &mut row_cols[first_z..lz0 + end] {
                    *cell |= y_bit;
                }
                row_hit = true;
                z_bounds.0 = z_bounds.0.min(first_z);
                z_bounds.1 = z_bounds.1.max(last_z);
            }
            if row_hit {
                x_bounds.0 = x_bounds.0.min(lx);
                x_bounds.1 = x_bounds.1.max(lx);
            }
        }
    }
}

/// Conservative check that `inner` lies strictly inside `outer` with rounding
/// headroom so skipping `inner` never drops a boundary block.
#[inline]
fn blob_enclosed(outer: &Blob, inner: &Blob) -> bool {
    let dr = outer.radius - inner.radius - 1.0e-5;
    if dr <= 0.0 {
        return false;
    }
    let dx = outer.centre[0] - inner.centre[0];
    let dy = outer.centre[1] - inner.centre[1];
    let dz = outer.centre[2] - inner.centre[2];
    dx * dx + dy * dy + dz * dz <= dr * dr
}

impl Ore {
    pub fn parse(json: &Value) -> Self {
        Self {
            scattered: json["type"] == "minecraft:scattered_ore",
            size: json["size"].as_i64().expect("an ore size") as i32,
            discard_on_air: json["discard_chance_on_air_exposure"]
                .as_f64()
                .unwrap_or(0.0) as f32,
            targets: json["targets"]
                .as_array()
                .expect("ore targets")
                .iter()
                .map(|t| (Rule::parse(&t["target"]), block::state(&t["state"])))
                .collect(),
        }
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
    ) -> bool {
        if self.scattered {
            return self.scatter(level, random, [x, y, z]);
        }
        let size = self.size as f32;
        let angle = random.next_f32() * PI;
        let spread = size / 8.0;
        // The ends lie along the angle by its sine and cosine in double
        // precision: `places/ore_edge.txt` has veins where single precision
        // would move a block on the edge.
        let (dx, dz) = (
            f64::from(angle).sin() * f64::from(spread),
            f64::from(angle).cos() * f64::from(spread),
        );
        let ends = [
            [
                f64::from(x) + dx,
                f64::from(y + random.below(3) - 2),
                f64::from(z) + dz,
            ],
            [
                f64::from(x) - dx,
                f64::from(y + random.below(3) - 2),
                f64::from(z) - dz,
            ],
        ];
        // The box every ball fits in.
        let margin = self.ball_reach();
        let reach = spread.ceil() as i32 + margin;
        let low = [x - reach, y - 2 - margin, z - reach];
        let width = 2 * reach;
        let height = 2 * (2 + margin);
        // A vein entirely above the ground is skipped.
        let buried = (low[0]..low[0] + width).any(|bx| {
            (low[2]..low[2] + width)
                .any(|bz| low[1] <= level.height(Heightmap::OceanFloorWg, bx, bz))
        });
        if !buried {
            return false;
        }
        self.fill(level, random, ends, low, [width, height])
    }

    /// Strings `size` balls from one end of the vein to the other, fattest
    /// half way, then offers each block inside any of them to the targets
    /// once. Every ball fits in the box from `low` that is `width` across
    /// and `height` tall. Says whether any block was placed.
    ///
    /// From the probe's traces: each ball draws one double for its girth,
    /// all before a block is looked at, and the blocks go in x, then z, then
    /// y order, which decides which air exposure draw each one gets. A ball
    /// sits its fraction of the way along in single precision and swells by
    /// the quantised sine plus one, also in single precision:
    /// `places/ore_sine.txt` and `places/ore_edge.txt` hold veins where any
    /// other rounding moves a block. A ball inside another changes nothing,
    /// so none are left out.
    fn fill(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        [from, to]: [[f64; 3]; 2],
        low: [i32; 3],
        [width, height]: [i32; 2],
    ) -> bool {
        let (width, height) = (width as usize, height as usize);
        let bounds = level.bounds();
        let girth = f64::from(self.size) / 16.0;
        let count = self.size.max(0) as usize;
        // Draw every ball's girth up front in exact vanilla order before
        // pruning enclosed balls or looking at any blocks.
        let mut stack_blobs = [Blob {
            centre: [0.0; 3],
            radius: 0.0,
        }; 64];
        let mut heap_blobs = Vec::new();
        let blobs: &mut [Blob] = if count <= stack_blobs.len() {
            &mut stack_blobs[..count]
        } else {
            heap_blobs.resize_with(count, || Blob {
                centre: [0.0; 3],
                radius: 0.0,
            });
            &mut heap_blobs
        };
        for (i, slot) in blobs.iter_mut().enumerate() {
            let along = i as f32 / self.size as f32;
            let swell = f64::from(trig::sin(f64::from(PI * along)) + 1.0);
            *slot = Blob {
                centre: std::array::from_fn(|axis| {
                    from[axis] + (to[axis] - from[axis]) * f64::from(along)
                }),
                radius: (swell * (random.next_f64() * girth) + 1.0) / 2.0,
            };
        }
        // Drop balls strictly enclosed in another ball. Since `blob_enclosed`
        // requires `outer.radius > inner.radius + 1e-5`, enclosure is acyclic
        // and transitive, so marking enclosed balls in place is exact.
        for i in 0..blobs.len() {
            let outer = blobs[i];
            if outer.radius < 0.0 {
                continue;
            }
            for (j, inner) in blobs.iter_mut().enumerate() {
                if j != i && inner.radius >= 0.0 && blob_enclosed(&outer, inner) {
                    inner.radius = -1.0;
                }
            }
        }
        let active: &[Blob] = blobs;

        let mut squares: [SmallAxis; 3] = Default::default();
        const MAX_COLS: usize = 768;
        if height <= 16 && width * width <= MAX_COLS {
            let mut cols = [0u16; MAX_COLS];
            let cols = &mut cols[..width * width];
            let mut x_bounds = (usize::MAX, 0usize);
            let mut z_bounds = (usize::MAX, 0usize);
            for ball in active {
                if ball.radius < 0.0 {
                    continue;
                }
                ball.mark_columns(
                    &mut squares,
                    low,
                    width,
                    bounds.min_y,
                    bounds.max_y,
                    cols,
                    &mut x_bounds,
                    &mut z_bounds,
                );
            }
            if x_bounds.0 > x_bounds.1 {
                return false;
            }
            let mut placed = false;
            for lx in x_bounds.0..=x_bounds.1 {
                let wx = low[0] + lx as i32;
                let row = lx * width;
                for lz in z_bounds.0..=z_bounds.1 {
                    let mut mask = cols[row + lz];
                    if mask == 0 {
                        continue;
                    }
                    let wz = low[2] + lz as i32;
                    while mask != 0 {
                        let ly = mask.trailing_zeros() as i32;
                        mask &= mask - 1;
                        let wy = low[1] + ly;
                        let current = level.block(wx, wy, wz);
                        let Some((_, state)) =
                            self.targets.iter().find(|(rule, _)| rule.test(current, wy))
                        else {
                            continue;
                        };
                        if self.keeps(level, random, [wx, wy, wz]) {
                            level.set_block(wx, wy, wz, *state);
                            placed = true;
                        }
                    }
                }
            }
            return placed;
        }

        // Fallback for oversized modded ore veins (`height > 16` or `width^2 > 768`).
        let index = |[x, y, z]: [i32; 3]| {
            let [x, y, z] = [x - low[0], y - low[1], z - low[2]].map(|n| n as usize);
            (x * width + z) * height + y
        };
        let mut inside = BitBuf::zeroed((width * width * height).div_ceil(64));
        let mut min_word = usize::MAX;
        let mut max_word = 0usize;
        {
            let words = inside.as_mut_slice();
            for ball in active {
                if ball.radius < 0.0 {
                    continue;
                }
                ball.mark(&mut squares, |cell| {
                    let bit = index(cell);
                    let w = bit >> 6;
                    words[w] |= 1u64 << (bit & 63);
                    min_word = min_word.min(w);
                    max_word = max_word.max(w);
                });
            }
        }
        if min_word > max_word {
            return false;
        }
        let mut placed = false;
        let words = inside.as_slice();
        for (word_offset, &bits_word) in words[min_word..=max_word].iter().enumerate() {
            let mut bits = bits_word;
            let word = min_word + word_offset;
            while bits != 0 {
                let bit = (word << 6) + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                let (column, y) = (bit / height, bit % height);
                let pos = [
                    low[0] + (column / width) as i32,
                    low[1] + y as i32,
                    low[2] + (column % width) as i32,
                ];
                let [x, y, z] = pos;
                if !(bounds.min_y..=bounds.max_y).contains(&y) {
                    continue;
                }
                // Only the first target that takes the block is tried: one
                // that loses the exposure draw doesn't hand it to the next.
                let current = level.block(x, y, z);
                let Some((_, state)) = self.targets.iter().find(|(rule, _)| rule.test(current, y))
                else {
                    continue;
                };
                if self.keeps(level, random, pos) {
                    level.set_block(x, y, z, *state);
                    placed = true;
                }
            }
        }
        placed
    }

    /// How far past its centre the fattest ball of the vein can reach, in
    /// whole blocks. A ball's radius is under `size / 16 + 1/2`, so that
    /// rounded up is enough for the box `place` checks and fills.
    fn ball_reach(&self) -> i32 {
        (self.size as f32 / 16.0 + 0.5).ceil() as i32
    }

    /// Up to `size` single blocks. Each may land one block further from
    /// the origin than the one before, up to seven.
    fn scatter(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        origin: [i32; 3],
    ) -> bool {
        for reach in 0..random.below(self.size + 1) {
            let reach = reach.min(7) as f32;
            let [x, y, z] = origin.map(|at| {
                let offset = (random.next_f32() - random.next_f32()) * reach;
                at + (offset + 0.5).floor() as i32
            });
            let current = level.block(x, y, z);
            for (rule, state) in &self.targets {
                if rule.test(current, y) && self.keeps(level, random, [x, y, z]) {
                    level.set_block(x, y, z, *state);
                    break;
                }
            }
        }
        true
    }

    /// Whether a block that a target accepts goes in: one that touches air
    /// may be left out, by chance.
    fn keeps(
        &self,
        level: &impl FeatureWorld,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
    ) -> bool {
        let exempt = if self.discard_on_air <= 0.0 {
            true
        } else if self.discard_on_air >= 1.0 {
            false
        } else {
            random.next_f32() >= self.discard_on_air
        };
        exempt
            || !Direction::ALL.iter().any(|d| {
                let [dx, dy, dz] = d.offset();
                level.block(x + dx, y + dy, z + dz).data().is_air()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Marking a ball row by row finds the same blocks as testing each one
    /// in its bounding cube, edges included.
    #[test]
    fn ball_marks_every_block_inside() {
        let mut random = FeatureRandom::new(7);
        let mut squares = Default::default();
        for _ in 0..20_000 {
            let ball = Blob {
                centre: std::array::from_fn(|_| random.next_f64() * 8.0 - 4.0),
                radius: (random.next_f64() * 9.0 + 1.0) / 2.0,
            };
            let mut marked = Vec::new();
            ball.mark(&mut squares, |cell| marked.push(cell));
            let span = |axis: usize| {
                let (middle, r) = (ball.centre[axis], ball.radius);
                (middle - r).floor() as i32..=(middle + r).floor() as i32
            };
            let mut expected = Vec::new();
            for x in span(0) {
                for y in span(1) {
                    for z in span(2) {
                        let reach: f64 = [x, y, z]
                            .iter()
                            .zip(ball.centre)
                            .map(|(&cell, middle)| {
                                let off = (f64::from(cell) + 0.5 - middle) / ball.radius;
                                off * off
                            })
                            .sum();
                        if reach < 1.0 {
                            expected.push([x, y, z]);
                        }
                    }
                }
            }
            assert_eq!(marked, expected, "{:?} {}", ball.centre, ball.radius);
        }
    }

    /// The box margin for every size vanilla accepts, 0 to 64, as recorded
    /// from the expression this replaced, which the `places` replays pin.
    #[test]
    fn ball_reach_covers_every_size() {
        for size in 0..=64 {
            let ore = Ore {
                size,
                discard_on_air: 0.0,
                targets: Box::new([]),
                scattered: false,
            };
            let expected = match size {
                0..=8 => 1,
                9..=24 => 2,
                25..=40 => 3,
                41..=56 => 4,
                _ => 5,
            };
            assert_eq!(ore.ball_reach(), expected, "size {size}");
        }
    }
}
