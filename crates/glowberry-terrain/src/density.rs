//! Density functions: the data-driven expressions that shape terrain.
//!
//! A [`Graph`] holds every function the generator uses as a flat list of
//! nodes. A named function referenced from several places becomes one node,
//! so per-position caches can key on it. Values are single precision
//! throughout; each operation rounds where vanilla's does, which the parity
//! tests check against vanilla's own output.
//!
//! Vanilla samples functions two ways: one block at a time, and a whole
//! volume at once. They agree everywhere except inside `upscale`, where
//! the volume path rounds the vertical interpolation differently, so [`Mode`] says which one to reproduce.

use std::{
    cell::Cell,
    collections::HashMap,
    sync::{Arc, Mutex},
};

use serde_json::Value;

use crate::{
    blended::{Blended, BlendedParams},
    noise::{NoiseParams, PairedGradientNoise},
    random::WorldRandom,
};

/// An index into [`Graph::nodes`].
pub type NodeId = u32;

/// Which of vanilla's two sampling paths to reproduce.
#[derive(Clone, Copy)]
pub enum Mode<'a> {
    /// One block at a time.
    Point,
    /// A volume at once.
    Volume,
    /// A volume at once, within a chunk whose `upscale` corners are
    /// already worked out.
    Chunk(&'a Lattices),
}

impl Mode<'_> {
    const POINT_TAG: u8 = 0;
    const VOLUME_TAG: u8 = 1;
    const CHUNK_TAG: u8 = 2;

    fn is_volume(self) -> bool {
        !matches!(self, Mode::Point)
    }

    #[inline(always)]
    fn tag(self) -> u8 {
        match self {
            Mode::Point => Self::POINT_TAG,
            Mode::Volume => Self::VOLUME_TAG,
            Mode::Chunk(_) => Self::CHUNK_TAG,
        }
    }
}

/// Which `4x8x4` `upscale` nodes a pass may read, computed once per generator.
pub struct LatticePlan {
    /// Per graph node, its lattice slot, or `Lattices::NONE`.
    slots: Box<[u8]>,
    /// Per lattice slot, the `input` node of that `Upscale`.
    inputs: Box<[NodeId]>,
}

impl LatticePlan {
    pub fn new(graph: &Graph, roots: &[NodeId]) -> Self {
        let mut nodes = Vec::new();
        let mut seen = vec![false; graph.nodes.len()];
        let mut stack = roots.to_vec();
        while let Some(id) = stack.pop() {
            if std::mem::replace(&mut seen[id as usize], true) {
                continue;
            }
            let node = &graph.nodes[id as usize];
            if let Node::Upscale {
                cells: [4, 8, 4], ..
            } = node
            {
                nodes.push(id);
            }
            node.for_each_child(|c| stack.push(c));
        }
        nodes.sort_unstable();
        let mut slots = vec![Lattices::NONE; graph.nodes.len()].into_boxed_slice();
        let mut inputs = Vec::with_capacity(nodes.len());
        for (slot, &id) in nodes.iter().enumerate() {
            slots[id as usize] = u8::try_from(slot).expect("fewer than 256 interpolated nodes");
            assert_ne!(slots[id as usize], Lattices::NONE);
            let Node::Upscale { input, .. } = graph.nodes[id as usize] else {
                unreachable!()
            };
            inputs.push(input);
        }
        Self {
            slots,
            inputs: inputs.into_boxed_slice(),
        }
    }
}

/// Shared cross-chunk cache of border 3D noise lattice columns (`cx in {0, 4}`
/// or `cz in {0, 4}`). Each chunk shares 16 of its 25 lattice columns with
/// adjacent chunks; caching those columns avoids redundant 3D noise evaluation
/// across chunks while never blocking (`try_lock` falls back to local compute).
pub(crate) struct BorderLatticeCache {
    shards: Box<[Mutex<Option<Box<LatticeShard>>>]>,
}

struct LatticeShard {
    ways: [[LatticeCacheEntry; 2]; BorderLatticeCache::SETS],
    lru: [u8; BorderLatticeCache::SETS],
}

#[derive(Clone, Copy)]
struct LatticeCacheEntry {
    slot: u8,
    x: i32,
    z: i32,
    computed: u64,
    values: [f32; BorderLatticeCache::MAX_LAYERS],
}

impl LatticeCacheEntry {
    const EMPTY: Self = Self {
        slot: 0,
        x: 0,
        z: 0,
        computed: 0,
        values: [0.0; BorderLatticeCache::MAX_LAYERS],
    };
}

impl BorderLatticeCache {
    const SHARDS: usize = 64;
    const SETS: usize = 32;
    const MAX_LAYERS: usize = 49;

    pub(crate) fn new() -> Self {
        let shards = (0..Self::SHARDS).map(|_| Mutex::new(None)).collect();
        Self { shards }
    }

    #[inline]
    fn hash(slot: u8, x: i32, z: i32) -> usize {
        let mut h = u64::from(slot).wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ ((x >> 2) as u32 as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9)
            ^ ((z >> 2) as u32 as u64).wrapping_mul(0x94d0_49bb_1331_11eb);
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^= h >> 33;
        h as usize
    }

    fn lookup(&self, slot: u8, x: i32, z: i32, wanted: u64, dst: &[Cell<f32>]) -> u64 {
        let h = Self::hash(slot, x, z);
        let shard_idx = h & (Self::SHARDS - 1);
        let set_idx = (h >> 6) & (Self::SETS - 1);
        let Ok(mut guard) = self.shards[shard_idx].try_lock() else {
            return 0;
        };
        let Some(shard) = guard.as_deref_mut() else {
            return 0;
        };
        for w in 0..2 {
            let entry = &shard.ways[set_idx][w];
            if entry.computed != 0 && entry.slot == slot && entry.x == x && entry.z == z {
                let hit = entry.computed & wanted;
                let mut bits = hit;
                while bits != 0 {
                    let l = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    dst[l].set(entry.values[l]);
                }
                shard.lru[set_idx] = w as u8;
                return hit;
            }
        }
        0
    }

    fn store(&self, slot: u8, x: i32, z: i32, mask: u64, src: &[Cell<f32>]) {
        if mask == 0 {
            return;
        }
        let h = Self::hash(slot, x, z);
        let shard_idx = h & (Self::SHARDS - 1);
        let set_idx = (h >> 6) & (Self::SETS - 1);
        let Ok(mut guard) = self.shards[shard_idx].try_lock() else {
            return;
        };
        let shard = guard.get_or_insert_with(|| {
            Box::new(LatticeShard {
                ways: [[LatticeCacheEntry::EMPTY; 2]; Self::SETS],
                lru: [0; Self::SETS],
            })
        });
        for w in 0..2 {
            let entry = &mut shard.ways[set_idx][w];
            if entry.computed != 0 && entry.slot == slot && entry.x == x && entry.z == z {
                let mut add = mask & !entry.computed;
                while add != 0 {
                    let l = add.trailing_zeros() as usize;
                    add &= add - 1;
                    entry.values[l] = src[l].get();
                }
                entry.computed |= mask;
                shard.lru[set_idx] = w as u8;
                return;
            }
        }
        let victim = usize::from(shard.lru[set_idx] ^ 1);
        let entry = &mut shard.ways[set_idx][victim];
        entry.slot = slot;
        entry.x = x;
        entry.z = z;
        entry.computed = mask;
        let mut bits = mask;
        while bits != 0 {
            let l = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            entry.values[l] = src[l].get();
        }
        shard.lru[set_idx] = victim as u8;
    }
}

/// The corner values of a chunk's `upscale` functions, evaluated lazily per
/// corner so unreachable branches (unused noodle caves and ore veins) never
/// sample their noises.
pub struct Lattices {
    /// The chunk's lowest block x and z.
    origin: [i32; 2],
    /// The y of layer zero of this slice.
    min_y: i32,
    /// The generator owns one immutable plan per compiled graph. Keeping it
    /// alive prevents address reuse from aliasing a different graph.
    plan: Arc<LatticePlan>,
    /// Optional shared cache of border lattice columns across chunks.
    border_cache: Option<Arc<BorderLatticeCache>>,
    /// Per `(slot, z, x)` corner column, bit `y` marks whether layer `y` has
    /// been computed. Overworld has 49 layers (<= 64).
    computed: Box<[Cell<u64>]>,
    /// Per node, the corners in `(z * 5 + x) * layers + y` order.
    values: Box<[Cell<f32>]>,
    /// Memo for `Mode::Volume` corner evaluations.
    memo: Memo,
    /// The first layer of corners held, counted in cells from the bottom
    /// of the overworld, and how many there are.
    first_layer: usize,
    layers: usize,
}

impl Lattices {
    const XZ: usize = 16 / 4 + 1;
    const COLS: usize = Self::XZ * Self::XZ;
    /// The y of layer zero.
    const BOTTOM: i32 = -64;
    const NONE: u8 = u8::MAX;

    /// Allocates lazy corner storage for every 4 by 8 `upscale` node `roots`
    /// reach, for the chunk at `chunk_x`, `chunk_z`.
    pub fn new(graph: &Graph, roots: &[NodeId], chunk_x: i32, chunk_z: i32) -> Self {
        Self::spanning(graph, roots, chunk_x, chunk_z, Self::BOTTOM, 384)
    }

    /// As [`Self::new`], reusing a precomputed [`LatticePlan`].
    pub fn from_plan(
        graph: &Graph,
        plan: &Arc<LatticePlan>,
        chunk_x: i32,
        chunk_z: i32,
        min_y: i32,
        height: i32,
    ) -> Self {
        Self::from_plan_cached(graph, plan, None, chunk_x, chunk_z, min_y, height)
    }

    /// As [`Self::from_plan`], optionally sharing border columns via `border_cache`.
    pub(crate) fn from_plan_cached(
        graph: &Graph,
        plan: &Arc<LatticePlan>,
        border_cache: Option<Arc<BorderLatticeCache>>,
        chunk_x: i32,
        chunk_z: i32,
        min_y: i32,
        height: i32,
    ) -> Self {
        let first_layer = ((min_y - Self::BOTTOM) / 8) as usize;
        let layers = (height / 8 + 1) as usize;
        assert!(layers <= 64, "lattice layers fit in u64 bitmask");
        let slot_count = plan.inputs.len();
        Self {
            origin: [chunk_x * 16, chunk_z * 16],
            min_y,
            plan: plan.clone(),
            border_cache,
            computed: vec![Cell::new(0u64); slot_count * Self::COLS].into_boxed_slice(),
            values: vec![Cell::new(0.0f32); slot_count * Self::COLS * layers].into_boxed_slice(),
            memo: Memo::new(graph),
            first_layer,
            layers,
        }
    }

    /// Resets this lattice storage for a new chunk without reallocating.
    /// Keeps the mode-independent 2D memo slots warm for overlapping neighbour
    /// quart columns and clears only the 3D point cache.
    pub fn reset(&mut self, chunk_x: i32, chunk_z: i32) {
        self.origin = [chunk_x * 16, chunk_z * 16];
        for bits in &self.computed {
            bits.set(0);
        }
        self.memo.clear_points();
    }

    /// Whether this lattice storage already holds corners for `(chunk_x, chunk_z)`.
    pub fn is_at(&self, chunk_x: i32, chunk_z: i32) -> bool {
        self.origin == [chunk_x * 16, chunk_z * 16]
    }

    /// Whether this lattice storage matches `plan` and `layers`.
    pub fn matches(&self, plan: &Arc<LatticePlan>, min_y: i32, height: i32) -> bool {
        let layers = (height / 8 + 1) as usize;
        self.min_y == min_y && self.layers == layers && Arc::ptr_eq(&self.plan, plan)
    }

    /// Shared 2D volume memo kept alongside this chunk's corners.
    pub(crate) fn memo(&self) -> &Memo {
        &self.memo
    }

    /// As [`Self::new`], for the `height` blocks from `min_y` only: the
    /// Nether's noise fills a third of what the overworld's does.
    pub fn spanning(
        graph: &Graph,
        roots: &[NodeId],
        chunk_x: i32,
        chunk_z: i32,
        min_y: i32,
        height: i32,
    ) -> Self {
        let plan = Arc::new(LatticePlan::new(graph, roots));
        Self::from_plan(graph, &plan, chunk_x, chunk_z, min_y, height)
    }

    /// Computes and caches corner `(slot, cx, cz, layer)` if not yet evaluated.
    #[inline(always)]
    fn get_corner(&self, graph: &Graph, slot: usize, cx: usize, cz: usize, layer: usize) -> f32 {
        let col = slot * Self::COLS + cz * Self::XZ + cx;
        let idx = col * self.layers + layer;
        let bit = 1u64 << layer;
        let bits = self.computed[col].get();
        if bits & bit != 0 {
            return self.values[idx].get();
        }
        let p = [
            self.origin[0] + cx as i32 * 4,
            self.min_y + layer as i32 * 8,
            self.origin[1] + cz as i32 * 4,
        ];
        let v = graph.sample_volume(self.plan.inputs[slot], p, &self.memo);
        self.values[idx].set(v);
        // Re-read in case evaluating `input` touched another corner in `col`.
        self.computed[col].set(self.computed[col].get() | bit);
        v
    }

    /// Evaluates every missing layer in `needed_bits` for one corner column
    /// `(slot, cx, cz)` in 8-layer vertical AVX2 batches.
    fn ensure_column_bits(
        &self,
        graph: &Graph,
        slot: usize,
        cx: usize,
        cz: usize,
        needed_bits: u64,
    ) {
        let col = slot * Self::COLS + cz * Self::XZ + cx;
        let mut missing = needed_bits & !self.computed[col].get();
        if missing == 0 {
            return;
        }
        let x = self.origin[0] + cx as i32 * 4;
        let z = self.origin[1] + cz as i32 * 4;
        let input = self.plan.inputs[slot];
        let off = col * self.layers;

        let is_border = cx == 0 || cx == Self::XZ - 1 || cz == 0 || cz == Self::XZ - 1;
        let cache = if is_border
            && self.min_y == Self::BOTTOM
            && self.layers <= BorderLatticeCache::MAX_LAYERS
        {
            self.border_cache.as_deref()
        } else {
            None
        };
        if let Some(cache) = cache {
            let hit = cache.lookup(
                slot as u8,
                x,
                z,
                missing,
                &self.values[off..off + self.layers],
            );
            if hit != 0 {
                let updated = self.computed[col].get() | hit;
                self.computed[col].set(updated);
                missing = needed_bits & !updated;
                if missing == 0 {
                    return;
                }
            }
        }

        let mut layers = [0u8; 64];
        let mut count = 0usize;
        while missing != 0 {
            let layer = missing.trailing_zeros() as u8;
            missing &= missing - 1;
            layers[count] = layer;
            count += 1;
        }

        let mut done_mask = 0u64;
        let mut i = 0usize;
        while i + 8 <= count {
            let chunk = &layers[i..i + 8];
            let ys = std::array::from_fn(|k| self.min_y + i32::from(chunk[k]) * 8);
            let vals = graph.sample_volume_8y(input, x, z, ys, &self.memo);
            for k in 0..8 {
                let l = usize::from(chunk[k]);
                self.values[off + l].set(vals[k]);
                done_mask |= 1u64 << l;
            }
            i += 8;
        }
        let rem = count - i;
        if rem >= 3 {
            let last_layer = layers[count - 1];
            let ys = std::array::from_fn(|k| {
                let l = if k < rem { layers[i + k] } else { last_layer };
                self.min_y + i32::from(l) * 8
            });
            let vals = graph.sample_volume_8y(input, x, z, ys, &self.memo);
            for k in 0..rem {
                let l = usize::from(layers[i + k]);
                self.values[off + l].set(vals[k]);
                done_mask |= 1u64 << l;
            }
        } else {
            for &layer in &layers[i..count] {
                let l = usize::from(layer);
                let p = [x, self.min_y + i32::from(layer) * 8, z];
                let v = graph.sample_volume(input, p, &self.memo);
                self.values[off + l].set(v);
                done_mask |= 1u64 << l;
            }
        }
        self.computed[col].set(self.computed[col].get() | done_mask);
        if let Some(cache) = cache {
            cache.store(
                slot as u8,
                x,
                z,
                done_mask,
                &self.values[off..off + self.layers],
            );
        }
    }

    /// Returns true if every corner of `Upscale` node `id` covering `y_range`
    /// across the entire chunk lies strictly inside `(min, max)` with rounding
    /// headroom, proving every interpolated block in `y_range` is in `[min, max)`.
    pub(crate) fn all_corners_strictly_inside(
        &self,
        graph: &Graph,
        id: NodeId,
        y_range: &std::ops::Range<i32>,
        min: f32,
        max: f32,
    ) -> bool {
        if y_range.start >= y_range.end {
            return true;
        }
        let slot = self.plan.slots[id as usize];
        if slot == Self::NONE {
            return false;
        }
        let slot = usize::from(slot);
        let max_layer = self.layers as i32 - 1;
        let first_layer = (y_range.start - self.min_y)
            .div_euclid(8)
            .clamp(0, max_layer) as usize;
        let last_layer =
            ((y_range.end - 1 - self.min_y).div_euclid(8) + 1).clamp(0, max_layer) as usize;
        let span = last_layer - first_layer + 1;
        let needed_bits = if span >= 64 {
            u64::MAX
        } else {
            ((1u64 << span) - 1) << first_layer
        };
        let safe_min = min + 1.0e-5;
        let safe_max = max - 1.0e-5;
        let base_col = slot * Self::COLS;
        for cz in 0..Self::XZ {
            for cx in 0..Self::XZ {
                self.ensure_column_bits(graph, slot, cx, cz, needed_bits);
                let col = base_col + cz * Self::XZ + cx;
                let off = col * self.layers;
                for l in first_layer..=last_layer {
                    let v = self.values[off + l].get();
                    if !(v >= safe_min && v <= safe_max) {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// Computes which lattice layers are needed by cells that have at least one
    /// `true` entry in `mask`.
    #[inline]
    fn wanted_layer_bits(&self, start: usize, mask: &[bool]) -> u64 {
        let mut cell = start / 8 - self.first_layer;
        let mut skip = start % 8;
        let mut bits = 0u64;
        let mut rest = mask;
        while !rest.is_empty() {
            let take = (8 - skip).min(rest.len());
            let (cell_mask, next) = rest.split_at(take);
            let any = if take == 8 {
                cell_mask[0]
                    | cell_mask[1]
                    | cell_mask[2]
                    | cell_mask[3]
                    | cell_mask[4]
                    | cell_mask[5]
                    | cell_mask[6]
                    | cell_mask[7]
            } else {
                cell_mask.iter().any(|&w| w)
            };
            if any {
                bits |= 0b11u64 << cell;
            }
            rest = next;
            cell += 1;
            skip = 0;
        }
        bits
    }

    /// The corner of node `id` at block `p`, which must be a corner in the
    /// chunk, if this covers it.
    #[inline]
    fn corner(&self, graph: &Graph, id: NodeId, p: [i32; 3]) -> Option<f32> {
        let slot = self.plan.slots[id as usize];
        if slot == Self::NONE {
            return None;
        }
        let x = ((p[0] - self.origin[0]) / 4) as usize;
        let z = ((p[2] - self.origin[1]) / 4) as usize;
        let y = ((p[1] - Self::BOTTOM) / 8) as usize - self.first_layer;
        Some(self.get_corner(graph, usize::from(slot), x, z, y))
    }

    /// Interpolates every block in `out` when no mask is active and applies
    /// `Unary::Squeeze` in the same pass, using 8-lane AVX2 on x86_64.
    pub(crate) fn fill_column_all_squeezed(
        &self,
        graph: &Graph,
        id: NodeId,
        [x, z]: [i32; 2],
        start: usize,
        out: &mut [f32],
    ) -> bool {
        let slot = self.plan.slots[id as usize];
        if slot == Self::NONE {
            return false;
        }
        let slot = usize::from(slot);
        let (lx, lz) = (x - self.origin[0], z - self.origin[1]);
        let (cx, cz) = ((lx / 4) as usize, (lz / 4) as usize);
        let (tx, tz) = ((lx % 4) as f32 * 0.25, (lz % 4) as f32 * 0.25);
        let layers = self.layers;
        let base_col = slot * Self::COLS;
        let col00 = base_col + cz * Self::XZ + cx;
        let col10 = col00 + 1;
        let col01 = col00 + Self::XZ;
        let col11 = col01 + 1;
        let off00 = col00 * layers;
        let off10 = col10 * layers;
        let off01 = col01 * layers;
        let off11 = col11 * layers;

        let first_cell = start / 8 - self.first_layer;
        let skip = start % 8;
        let last_cell = (start + out.len() - 1) / 8 - self.first_layer;
        let needed_bits = ((1u64 << (last_cell - first_cell + 2)) - 1) << first_cell;
        let ready = self.computed[col00].get()
            & self.computed[col10].get()
            & self.computed[col01].get()
            & self.computed[col11].get();
        if ready & needed_bits != needed_bits {
            self.ensure_column_bits(graph, slot, cx, cz, needed_bits);
            self.ensure_column_bits(graph, slot, cx + 1, cz, needed_bits);
            self.ensure_column_bits(graph, slot, cx, cz + 1, needed_bits);
            self.ensure_column_bits(graph, slot, cx + 1, cz + 1, needed_bits);
        }

        let values = &self.values;
        let layer_val = |l: usize| {
            let c00 = values[off00 + l].get();
            let c10 = values[off10 + l].get();
            let c01 = values[off01 + l].get();
            let c11 = values[off11 + l].get();
            weighted(tz, weighted(tx, c00, c10), weighted(tx, c01, c11))
        };

        if skip == 0 && out.len().is_multiple_of(8) {
            #[cfg(target_arch = "x86_64")]
            if std::arch::is_x86_feature_detected!("avx2") {
                // SAFETY: Runtime check above guarantees AVX2 support.
                #[allow(unsafe_code)]
                unsafe {
                    fill_squeezed_cells_avx2(out, first_cell, layer_val);
                }
                return true;
            }
            let mut floor = layer_val(first_cell);
            for (k, blocks) in out.as_chunks_mut::<8>().0.iter_mut().enumerate() {
                let ceiling = layer_val(first_cell + k + 1);
                let diff = ceiling - floor;
                blocks[0] = Unary::Squeeze.apply(floor);
                blocks[1] = Unary::Squeeze.apply(floor + 0.125 * diff);
                blocks[2] = Unary::Squeeze.apply(floor + 0.25 * diff);
                blocks[3] = Unary::Squeeze.apply(floor + 0.375 * diff);
                blocks[4] = Unary::Squeeze.apply(floor + 0.5 * diff);
                blocks[5] = Unary::Squeeze.apply(floor + 0.625 * diff);
                blocks[6] = Unary::Squeeze.apply(floor + 0.75 * diff);
                blocks[7] = Unary::Squeeze.apply(floor + 0.875 * diff);
                floor = ceiling;
            }
            return true;
        }
        let mut floor = layer_val(first_cell);
        let mut cell = first_cell;
        let mut s = skip;
        let mut rest = out;
        while !rest.is_empty() {
            let take = (8 - s).min(rest.len());
            let (blocks, next_rest) = rest.split_at_mut(take);
            let ceiling = layer_val(cell + 1);
            let diff = ceiling - floor;
            for (i, value) in blocks.iter_mut().enumerate() {
                *value = Unary::Squeeze.apply(floor + ((s + i) as f32 * 0.125) * diff);
            }
            floor = ceiling;
            rest = next_rest;
            cell += 1;
            s = 0;
        }
        true
    }

    /// Checks the 8 corners of `Upscale` node `id` for each cell bit set in
    /// `cells_mask` at sub-column `(cx, cz)`, returning the subset of
    /// `cells_mask` whose corners are NOT all strictly inside `[min, max)`.
    /// Returns `None` if `id` is not a lattice slot.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn active_range_choice_cells(
        &self,
        graph: &Graph,
        id: NodeId,
        cx: usize,
        cz: usize,
        cells_mask: u64,
        min: f32,
        max: f32,
    ) -> Option<u64> {
        let slot = self.plan.slots[id as usize];
        if slot == Self::NONE {
            return None;
        }
        if cells_mask == 0 {
            return Some(0);
        }
        let slot = usize::from(slot);
        let layers = self.layers;
        let base_col = slot * Self::COLS;
        let col00 = base_col + cz * Self::XZ + cx;
        let col10 = col00 + 1;
        let col01 = col00 + Self::XZ;
        let col11 = col01 + 1;
        let off00 = col00 * layers;
        let off10 = col10 * layers;
        let off01 = col01 * layers;
        let off11 = col11 * layers;

        let needed_bits = cells_mask | (cells_mask << 1);
        let ready = self.computed[col00].get()
            & self.computed[col10].get()
            & self.computed[col01].get()
            & self.computed[col11].get();
        if ready & needed_bits != needed_bits {
            self.ensure_column_bits(graph, slot, cx, cz, needed_bits);
            self.ensure_column_bits(graph, slot, cx + 1, cz, needed_bits);
            self.ensure_column_bits(graph, slot, cx, cz + 1, needed_bits);
            self.ensure_column_bits(graph, slot, cx + 1, cz + 1, needed_bits);
        }

        let safe_min = min + 1.0;
        let safe_max = max - 1.0e-6;
        let values = &self.values;
        let mut active = 0u64;
        let mut remaining = cells_mask;
        while remaining != 0 {
            let cell = remaining.trailing_zeros() as usize;
            remaining &= remaining - 1;
            let a00 = values[off00 + cell].get();
            let a10 = values[off10 + cell].get();
            let a01 = values[off01 + cell].get();
            let a11 = values[off11 + cell].get();
            let b00 = values[off00 + cell + 1].get();
            let b10 = values[off10 + cell + 1].get();
            let b01 = values[off01 + cell + 1].get();
            let b11 = values[off11 + cell + 1].get();
            let lo = a00
                .min(a10)
                .min(a01)
                .min(a11)
                .min(b00)
                .min(b10)
                .min(b01)
                .min(b11);
            let hi = a00
                .max(a10)
                .max(a01)
                .max(a11)
                .max(b00)
                .max(b10)
                .max(b01)
                .max(b11);
            if !(lo >= safe_min && hi < safe_max) {
                active |= 1u64 << cell;
            }
        }
        Some(active)
    }

    /// Interpolates every block in `out` when no mask is active.
    pub(crate) fn fill_column_all(
        &self,
        graph: &Graph,
        id: NodeId,
        [x, z]: [i32; 2],
        start: usize,
        out: &mut [f32],
    ) -> bool {
        let slot = self.plan.slots[id as usize];
        if slot == Self::NONE {
            return false;
        }
        let slot = usize::from(slot);
        let (lx, lz) = (x - self.origin[0], z - self.origin[1]);
        let (cx, cz) = ((lx / 4) as usize, (lz / 4) as usize);
        let (tx, tz) = ((lx % 4) as f32 * 0.25, (lz % 4) as f32 * 0.25);
        let layers = self.layers;
        let base_col = slot * Self::COLS;
        let col00 = base_col + cz * Self::XZ + cx;
        let col10 = col00 + 1;
        let col01 = col00 + Self::XZ;
        let col11 = col01 + 1;
        let off00 = col00 * layers;
        let off10 = col10 * layers;
        let off01 = col01 * layers;
        let off11 = col11 * layers;

        let first_cell = start / 8 - self.first_layer;
        let skip = start % 8;
        let last_cell = (start + out.len() - 1) / 8 - self.first_layer;
        let needed_bits = ((1u64 << (last_cell - first_cell + 2)) - 1) << first_cell;
        let ready = self.computed[col00].get()
            & self.computed[col10].get()
            & self.computed[col01].get()
            & self.computed[col11].get();
        if ready & needed_bits != needed_bits {
            self.ensure_column_bits(graph, slot, cx, cz, needed_bits);
            self.ensure_column_bits(graph, slot, cx + 1, cz, needed_bits);
            self.ensure_column_bits(graph, slot, cx, cz + 1, needed_bits);
            self.ensure_column_bits(graph, slot, cx + 1, cz + 1, needed_bits);
        }

        let values = &self.values;
        let layer_val = |l: usize| {
            let c00 = values[off00 + l].get();
            let c10 = values[off10 + l].get();
            let c01 = values[off01 + l].get();
            let c11 = values[off11 + l].get();
            weighted(tz, weighted(tx, c00, c10), weighted(tx, c01, c11))
        };

        if skip == 0 && out.len().is_multiple_of(8) {
            #[cfg(target_arch = "x86_64")]
            if std::arch::is_x86_feature_detected!("avx2") {
                // SAFETY: Runtime check above guarantees AVX2 support.
                #[allow(unsafe_code)]
                unsafe {
                    fill_cells_avx2(out, first_cell, layer_val);
                }
                return true;
            }
            let mut floor = layer_val(first_cell);
            for (k, blocks) in out.as_chunks_mut::<8>().0.iter_mut().enumerate() {
                let ceiling = layer_val(first_cell + k + 1);
                let diff = ceiling - floor;
                blocks[0] = floor;
                blocks[1] = floor + 0.125 * diff;
                blocks[2] = floor + 0.25 * diff;
                blocks[3] = floor + 0.375 * diff;
                blocks[4] = floor + 0.5 * diff;
                blocks[5] = floor + 0.625 * diff;
                blocks[6] = floor + 0.75 * diff;
                blocks[7] = floor + 0.875 * diff;
                floor = ceiling;
            }
            return true;
        }
        let mut floor = layer_val(first_cell);
        let mut cell = first_cell;
        let mut s = skip;
        let mut rest = out;
        while !rest.is_empty() {
            let take = (8 - s).min(rest.len());
            let (blocks, next_rest) = rest.split_at_mut(take);
            let ceiling = layer_val(cell + 1);
            let diff = ceiling - floor;
            for (i, value) in blocks.iter_mut().enumerate() {
                *value = floor + ((s + i) as f32 * 0.125) * diff;
            }
            floor = ceiling;
            rest = next_rest;
            cell += 1;
            s = 0;
        }
        true
    }

    /// Classifies blocks where an `Upscale` node falls outside `[min, max)` on
    /// masked positions, short-circuiting any 8-block cell whose eight corners
    /// are all strictly inside `[min, max)`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn range_choice_out_mask(
        &self,
        graph: &Graph,
        id: NodeId,
        [x, z]: [i32; 2],
        start: usize,
        mask: &[bool],
        min: f32,
        max: f32,
        out_mask: &mut [bool],
    ) -> Option<(usize, usize)> {
        let slot = self.plan.slots[id as usize];
        if slot == Self::NONE {
            return None;
        }
        let slot = usize::from(slot);
        let (lx, lz) = (x - self.origin[0], z - self.origin[1]);
        let (cx, cz) = ((lx / 4) as usize, (lz / 4) as usize);
        let (tx, tz) = ((lx % 4) as f32 * 0.25, (lz % 4) as f32 * 0.25);
        let layers = self.layers;
        let base_col = slot * Self::COLS;
        let col00 = base_col + cz * Self::XZ + cx;
        let col10 = col00 + 1;
        let col01 = col00 + Self::XZ;
        let col11 = col01 + 1;
        let off00 = col00 * layers;
        let off10 = col10 * layers;
        let off01 = col01 * layers;
        let off11 = col11 * layers;

        let mut cell = start / 8 - self.first_layer;
        let mut skip = start % 8;
        let last_cell = (start + mask.len() - 1) / 8 - self.first_layer;
        let needed_bits = ((1u64 << (last_cell - cell + 2)) - 1) << cell;
        let ready = self.computed[col00].get()
            & self.computed[col10].get()
            & self.computed[col01].get()
            & self.computed[col11].get();
        if ready & needed_bits != needed_bits {
            let wanted_bits = self.wanted_layer_bits(start, mask);
            if wanted_bits == 0 {
                return Some((usize::MAX, 0));
            }
            if ready & wanted_bits != wanted_bits {
                self.ensure_column_bits(graph, slot, cx, cz, wanted_bits);
                self.ensure_column_bits(graph, slot, cx + 1, cz, wanted_bits);
                self.ensure_column_bits(graph, slot, cx, cz + 1, wanted_bits);
                self.ensure_column_bits(graph, slot, cx + 1, cz + 1, wanted_bits);
            }
        }

        let safe_min = min + 1.0;
        let safe_max = max - 1.0e-6;
        let values = &self.values;
        let mut out_first = usize::MAX;
        let mut out_end = 0usize;
        let mut offset = 0usize;
        while offset < mask.len() {
            let take = (8 - skip).min(mask.len() - offset);
            let cell_mask = &mask[offset..offset + take];
            let any_wanted = if take == 8 {
                let bytes: [u8; 8] = std::array::from_fn(|i| u8::from(cell_mask[i]));
                u64::from_ne_bytes(bytes) != 0
            } else {
                cell_mask.iter().any(|&w| w)
            };
            if any_wanted {
                let a00 = values[off00 + cell].get();
                let a10 = values[off10 + cell].get();
                let a01 = values[off01 + cell].get();
                let a11 = values[off11 + cell].get();
                let b00 = values[off00 + cell + 1].get();
                let b10 = values[off10 + cell + 1].get();
                let b01 = values[off01 + cell + 1].get();
                let b11 = values[off11 + cell + 1].get();
                let lo = a00
                    .min(a10)
                    .min(a01)
                    .min(a11)
                    .min(b00)
                    .min(b10)
                    .min(b01)
                    .min(b11);
                let hi = a00
                    .max(a10)
                    .max(a01)
                    .max(a11)
                    .max(b00)
                    .max(b10)
                    .max(b01)
                    .max(b11);
                if !(lo >= safe_min && hi < safe_max) {
                    let floor = weighted(tz, weighted(tx, a00, a10), weighted(tx, a01, a11));
                    let ceiling = weighted(tz, weighted(tx, b00, b10), weighted(tx, b01, b11));
                    if !(floor.min(ceiling) >= safe_min && floor.max(ceiling) < safe_max) {
                        let diff = ceiling - floor;
                        for (i, &req) in cell_mask.iter().enumerate() {
                            if req {
                                let v = floor + ((skip + i) as f32 * 0.125) * diff;
                                if !(v >= min && v < max) {
                                    let pos = offset + i;
                                    out_mask[pos] = true;
                                    out_first = out_first.min(pos);
                                    out_end = pos + 1;
                                }
                            }
                        }
                    }
                }
            }
            offset += take;
            cell += 1;
            skip = 0;
        }
        Some((out_first, out_end))
    }

    /// Interpolates just the heights the current branch of the density
    /// graph needs, skipping any 8-block cell where `mask` is entirely false.
    pub(crate) fn fill_column(
        &self,
        graph: &Graph,
        id: NodeId,
        [x, z]: [i32; 2],
        start: usize,
        mut out: &mut [f32],
        mut mask: &[bool],
    ) -> bool {
        let slot = self.plan.slots[id as usize];
        if slot == Self::NONE {
            return false;
        }
        let slot = usize::from(slot);
        let (lx, lz) = (x - self.origin[0], z - self.origin[1]);
        let (cx, cz) = ((lx / 4) as usize, (lz / 4) as usize);
        let (tx, tz) = ((lx % 4) as f32 * 0.25, (lz % 4) as f32 * 0.25);
        let layers = self.layers;
        let base_col = slot * Self::COLS;
        let col00 = base_col + cz * Self::XZ + cx;
        let col10 = col00 + 1;
        let col01 = col00 + Self::XZ;
        let col11 = col01 + 1;
        let off00 = col00 * layers;
        let off10 = col10 * layers;
        let off01 = col01 * layers;
        let off11 = col11 * layers;

        let (mut cell, mut skip) = (start / 8 - self.first_layer, start % 8);
        let last_cell = (start + out.len() - 1) / 8 - self.first_layer;
        let needed_bits = ((1u64 << (last_cell - cell + 2)) - 1) << cell;
        let ready = self.computed[col00].get()
            & self.computed[col10].get()
            & self.computed[col01].get()
            & self.computed[col11].get();
        if ready & needed_bits != needed_bits {
            let wanted_bits = self.wanted_layer_bits(start, mask);
            if wanted_bits == 0 {
                return true;
            }
            if ready & wanted_bits != wanted_bits {
                self.ensure_column_bits(graph, slot, cx, cz, wanted_bits);
                self.ensure_column_bits(graph, slot, cx + 1, cz, wanted_bits);
                self.ensure_column_bits(graph, slot, cx, cz + 1, wanted_bits);
                self.ensure_column_bits(graph, slot, cx + 1, cz + 1, wanted_bits);
            }
        }

        let mut prev_floor: Option<(usize, f32)> = None;
        let values = &self.values;
        while !out.is_empty() {
            let take = (8 - skip).min(out.len());
            let (blocks, rest_out) = out.split_at_mut(take);
            let (cell_mask, rest_mask) = mask.split_at(take);
            let any_wanted = if take == 8 {
                let bytes: [u8; 8] = std::array::from_fn(|i| u8::from(cell_mask[i]));
                u64::from_ne_bytes(bytes) != 0
            } else {
                cell_mask.iter().any(|&w| w)
            };
            if any_wanted {
                let floor = match prev_floor {
                    Some((j, val)) if j == cell => val,
                    _ => {
                        let c00 = values[off00 + cell].get();
                        let c10 = values[off10 + cell].get();
                        let c01 = values[off01 + cell].get();
                        let c11 = values[off11 + cell].get();
                        weighted(tz, weighted(tx, c00, c10), weighted(tx, c01, c11))
                    }
                };
                let next = cell + 1;
                let ceiling = {
                    let c00 = values[off00 + next].get();
                    let c10 = values[off10 + next].get();
                    let c01 = values[off01 + next].get();
                    let c11 = values[off11 + next].get();
                    weighted(tz, weighted(tx, c00, c10), weighted(tx, c01, c11))
                };
                prev_floor = Some((next, ceiling));
                let diff = ceiling - floor;
                if skip == 0 && blocks.len() == 8 {
                    blocks[0] = floor;
                    blocks[1] = floor + 0.125 * diff;
                    blocks[2] = floor + 0.25 * diff;
                    blocks[3] = floor + 0.375 * diff;
                    blocks[4] = floor + 0.5 * diff;
                    blocks[5] = floor + 0.625 * diff;
                    blocks[6] = floor + 0.75 * diff;
                    blocks[7] = floor + 0.875 * diff;
                } else {
                    for (i, value) in blocks.iter_mut().enumerate() {
                        *value = floor + ((skip + i) as f32 * 0.125) * diff;
                    }
                }
            }
            out = rest_out;
            mask = rest_mask;
            cell += 1;
            skip = 0;
        }
        true
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
#[allow(unsafe_code)]
unsafe fn fill_cells_avx2(out: &mut [f32], first_cell: usize, layer_val: impl Fn(usize) -> f32) {
    use std::arch::x86_64::*;

    const STEPS: [f32; 8] = [0.0, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875];
    // SAFETY: `STEPS` holds 8 `f32` values matching 256-bit load width.
    let steps = unsafe { _mm256_loadu_ps(STEPS.as_ptr()) };

    let mut floor = layer_val(first_cell);
    for (k, blocks) in out.as_chunks_mut::<8>().0.iter_mut().enumerate() {
        let ceiling = layer_val(first_cell + k + 1);
        let diff = ceiling - floor;
        let v = _mm256_add_ps(
            _mm256_set1_ps(floor),
            _mm256_mul_ps(steps, _mm256_set1_ps(diff)),
        );
        // SAFETY: `blocks` is `[f32; 8]`, matching 256-bit store width.
        unsafe { _mm256_storeu_ps(blocks.as_mut_ptr(), v) };
        floor = ceiling;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
#[allow(unsafe_code)]
unsafe fn fill_squeezed_cells_avx2(
    out: &mut [f32],
    first_cell: usize,
    layer_val: impl Fn(usize) -> f32,
) {
    use std::arch::x86_64::*;

    const STEPS: [f32; 8] = [0.0, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875];
    // SAFETY: `STEPS` holds 8 `f32` values matching 256-bit load width.
    let steps = unsafe { _mm256_loadu_ps(STEPS.as_ptr()) };
    let neg1 = _mm256_set1_ps(-1.0);
    let pos1 = _mm256_set1_ps(1.0);
    let half = _mm256_set1_ps(0.5);
    let twenty_four = _mm256_set1_ps(24.0);

    let mut floor = layer_val(first_cell);
    for (k, blocks) in out.as_chunks_mut::<8>().0.iter_mut().enumerate() {
        let ceiling = layer_val(first_cell + k + 1);
        let diff = ceiling - floor;
        let v = _mm256_add_ps(
            _mm256_set1_ps(floor),
            _mm256_mul_ps(steps, _mm256_set1_ps(diff)),
        );
        // Put `v` second so NaN propagates identically to `f32::clamp`.
        let t = _mm256_min_ps(pos1, _mm256_max_ps(neg1, v));
        let t3 = _mm256_mul_ps(_mm256_mul_ps(t, t), t);
        let squeezed = _mm256_sub_ps(_mm256_mul_ps(t, half), _mm256_div_ps(t3, twenty_four));
        // SAFETY: `blocks` is `[f32; 8]` matching 256-bit store width.
        unsafe { _mm256_storeu_ps(blocks.as_mut_ptr(), squeezed) };
        floor = ceiling;
    }
}

/// Remembers the values of functions that depend only on the column, so a
/// pass over many blocks works each out once per column rather than once
/// per block. Vanilla's data marks the costly ones with `cache`, and every
/// such value here is one of those or cheaper. Each node keeps one value
/// for each of 16 columns. The slot comes from the block's position in steps
/// of 4 within a chunk, so a chunk's 16 biome columns get one each, and from
/// which chunk it is in, so the four corners of a chunk do too. Passes that
/// finish a column before moving on hit every time.
pub struct Memo {
    /// Per node, where its slots start, or `NONE` if it isn't remembered.
    first: Box<[u32]>,
    /// Each slot holds the column's x and z and the value.
    slots: Box<[std::cell::Cell<(i32, i32, f32)>]>,
    /// Per node, its slot in `points` if it is a `cache` that varies with y.
    point_slot: Box<[u32]>,
    /// The last block each such node was asked for, and its value there, as
    /// a value is often wanted twice in a row (by a choice and its branch).
    points: Box<[std::cell::Cell<PointValue>]>,
}

/// A block, the sampling mode tag, and the value there.
type PointValue = ([i32; 3], u8, f32);

impl Memo {
    const NONE: u32 = u32::MAX;
    /// Direct-mapped 8 by 8 quart-column window so a chunk's 6 by 6 biome ring
    /// never collides with itself and overlapping border columns stay warm
    /// across adjacent chunks.
    const PER_NODE: usize = 64;
    const EMPTY: (i32, i32, f32) = (i32::MIN, i32::MIN, 0.0);
    const NO_POINT: PointValue = ([i32::MIN; 3], u8::MAX, 0.0);

    pub fn new(graph: &Graph) -> Self {
        let mut mode_dependent = vec![false; graph.nodes.len()];
        for (i, node) in graph.nodes.iter().enumerate() {
            mode_dependent[i] = match node {
                Node::Upscale { input, cells } => cells[1] != 1 || mode_dependent[*input as usize],
                Node::Noise {
                    shift: None,
                    xz_scale,
                    y_scale,
                    ..
                } => (*xz_scale != 0.0 && *xz_scale != 1.0) || (*y_scale != 0.0 && *y_scale != 1.0),
                _ => {
                    let mut dep = false;
                    node.for_each_child(|c| dep |= mode_dependent[c as usize]);
                    dep
                }
            };
        }
        let mut count = 0;
        let first = graph
            .nodes
            .iter()
            .zip(&graph.axes)
            .enumerate()
            .map(|(i, (node, axes))| {
                let cheap = matches!(node, Node::Constant(_) | Node::Gradient(_));
                if axes & AXIS_Y != 0 || cheap || mode_dependent[i] {
                    return Self::NONE;
                }
                count += 1;
                ((count - 1) * Self::PER_NODE) as u32
            })
            .collect();
        let mut points = 0;
        let point_slot = graph
            .nodes
            .iter()
            .zip(&graph.axes)
            .map(|(node, axes)| {
                if !matches!(node, Node::Cache(_)) || axes & AXIS_Y == 0 {
                    return Self::NONE;
                }
                points += 1;
                points - 1
            })
            .collect();
        Self {
            first,
            slots: vec![std::cell::Cell::new(Self::EMPTY); count * Self::PER_NODE].into(),
            point_slot,
            points: vec![std::cell::Cell::new(Self::NO_POINT); points as usize].into(),
        }
    }

    /// Forgets everything, so the memo can serve another pass.
    pub fn clear(&self) {
        self.slots.iter().for_each(|s| s.set(Self::EMPTY));
        self.points.iter().for_each(|s| s.set(Self::NO_POINT));
    }

    /// Forgets only the 3D point cache, keeping mode-independent 2D slots warm.
    pub(crate) fn clear_points(&self) {
        self.points.iter().for_each(|s| s.set(Self::NO_POINT));
    }

    #[inline(always)]
    fn point(&self, id: NodeId) -> Option<&std::cell::Cell<PointValue>> {
        let slot = self.point_slot[id as usize];
        (slot != Self::NONE).then(|| &self.points[slot as usize])
    }

    #[inline(always)]
    fn slot(&self, id: NodeId, [x, _, z]: [i32; 3]) -> Option<&std::cell::Cell<(i32, i32, f32)>> {
        let first = self.first[id as usize];
        if first == Self::NONE {
            return None;
        }
        let column = (((x >> 2) & 7) | (((z >> 2) & 7) << 3)) as usize;
        Some(&self.slots[first as usize + column])
    }
}

/// Tiny stack cache for 3D `Node::Cache` entries during one 8-layer column batch.
struct Cache8 {
    entries: [(NodeId, [f32; 8]); 8],
    len: usize,
}

impl Default for Cache8 {
    fn default() -> Self {
        Self {
            entries: [(0, [0.0; 8]); 8],
            len: 0,
        }
    }
}

impl Cache8 {
    #[inline]
    fn get(&self, id: NodeId) -> Option<[f32; 8]> {
        for &(key, vals) in &self.entries[..self.len] {
            if key == id {
                return Some(vals);
            }
        }
        None
    }

    #[inline]
    fn insert(&mut self, id: NodeId, vals: [f32; 8]) {
        if self.len < self.entries.len() {
            self.entries[self.len] = (id, vals);
            self.len += 1;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    fn pick(self, [x, y, z]: [i32; 3]) -> i32 {
        match self {
            Axis::X => x,
            Axis::Y => y,
            Axis::Z => z,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Binary {
    Add,
    Sub,
    Mul,
    Div,
    Min,
    Max,
}

impl Binary {
    #[inline(always)]
    pub fn apply(self, a: f32, b: f32) -> f32 {
        match self {
            Binary::Add => a + b,
            Binary::Sub => a - b,
            // A zero on the left gives positive zero without the right.
            Binary::Mul => {
                if a == 0.0 {
                    0.0
                } else {
                    a * b
                }
            }
            Binary::Div => a / b,
            Binary::Min => a.min(b),
            Binary::Max => a.max(b),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Unary {
    Abs,
    Square,
    Cube,
    HalfNegative,
    QuarterNegative,
    Squeeze,
    Negate,
}

impl Unary {
    #[inline(always)]
    pub fn apply(self, v: f32) -> f32 {
        match self {
            Unary::Abs => v.abs(),
            Unary::Square => v * v,
            Unary::Cube => v * v * v,
            Unary::HalfNegative => {
                if v > 0.0 {
                    v
                } else {
                    v * 0.5
                }
            }
            Unary::QuarterNegative => {
                if v > 0.0 {
                    v
                } else {
                    v * 0.25
                }
            }
            Unary::Squeeze => {
                let t = v.clamp(-1.0, 1.0);
                t / 2.0 - t * t * t / 24.0
            }
            Unary::Negate => -v,
        }
    }
}

/// `lerp`'s blend: unclamped, except that an alpha of exactly one gives the
/// second value itself rather than `a + (b - a)`, which can round away from it.
/// An alpha of zero with a finite non-zero `a` avoids evaluating `b` altogether,
/// since `a + 0.0 * (b - a) == a` bit-for-bit in IEEE-754.
#[inline(always)]
pub fn lerp_exact(t: f32, a: impl FnOnce() -> f32, b: impl FnOnce() -> f32) -> f32 {
    if t == 1.0 {
        return b();
    }
    let a = a();
    if t == 0.0 && a.is_finite() && a != 0.0 {
        return a;
    }
    a + t * (b() - a)
}

/// A clamped linear ramp along one axis.
#[derive(Clone, Copy, Debug)]
pub struct Gradient {
    pub axis: Axis,
    pub from: i32,
    pub from_value: f32,
    pub slope: f32,
    pub low: f32,
    pub high: f32,
}

impl Gradient {
    #[inline(always)]
    pub fn at(&self, coordinate: i32) -> f32 {
        let v = self.from_value + (coordinate.wrapping_sub(self.from)) as f32 * self.slope;
        v.clamp(self.low, self.high)
    }
}

/// A cubic Hermite spline over one coordinate function.
#[derive(Clone, Debug)]
pub struct Spline {
    pub coordinate: NodeId,
    pub locations: Box<[f32]>,
    pub values: Box<[SplineValue]>,
    pub derivatives: Box<[f32]>,
}

#[derive(Clone, Debug)]
pub enum SplineValue {
    Constant(f32),
    Spline(Box<Spline>),
}

#[derive(Clone, Debug)]
pub enum Node {
    Constant(f32),
    Gradient(Gradient),
    Noise {
        noise: u32,
        xz_scale: f64,
        y_scale: f64,
        shift: Option<[NodeId; 2]>,
    },
    /// Four times a noise sampled at a quarter of `(x, 0, z)`.
    ShiftA(u32),
    /// Four times a noise sampled at a quarter of `(z, x, 0)`.
    ShiftB(u32),
    Blended(u32),
    Binary(Binary, NodeId, NodeId),
    /// The operand times a constant reciprocal; dividing by a constant
    /// multiplies by its rounded reciprocal.
    MulConst(NodeId, f32),
    Unary(Unary, NodeId),
    Clamp(NodeId, f32, f32),
    Lerp {
        alpha: NodeId,
        first: NodeId,
        second: NodeId,
    },
    RangeChoice {
        input: NodeId,
        min: f32,
        max: f32,
        inside: NodeId,
        outside: NodeId,
    },
    IntervalSelect {
        input: NodeId,
        thresholds: Box<[f32]>,
        functions: Box<[NodeId]>,
    },
    Spline(Box<Spline>),
    Upscale {
        input: NodeId,
        cells: [i32; 3],
    },
    /// A marker that the value is worth keeping per position; it doesn't
    /// change the value.
    Cache(NodeId),
    FindTopSurface {
        density: NodeId,
        upper: NodeId,
        lower: i32,
        cell: i32,
    },
}

impl Node {
    /// Calls `f` with each node this one reads.
    pub fn for_each_child(&self, mut f: impl FnMut(NodeId)) {
        match self {
            Node::Constant(_)
            | Node::Gradient(_)
            | Node::ShiftA(_)
            | Node::ShiftB(_)
            | Node::Blended(_) => {}
            Node::Noise { shift, .. } => shift.iter().flatten().for_each(|&c| f(c)),
            Node::Binary(_, a, b) => {
                f(*a);
                f(*b);
            }
            Node::MulConst(a, _)
            | Node::Unary(_, a)
            | Node::Clamp(a, _, _)
            | Node::Cache(a)
            | Node::Upscale { input: a, .. } => f(*a),
            Node::Lerp {
                alpha,
                first,
                second,
            } => [alpha, first, second].into_iter().for_each(|&c| f(c)),
            Node::RangeChoice {
                input,
                inside,
                outside,
                ..
            } => [input, inside, outside].into_iter().for_each(|&c| f(c)),
            Node::IntervalSelect {
                input, functions, ..
            } => {
                f(*input);
                functions.iter().for_each(|&c| f(c));
            }
            Node::Spline(spline) => spline.for_each_input(&mut f),
            Node::FindTopSurface { density, upper, .. } => {
                f(*density);
                f(*upper);
            }
        }
    }
}

impl Spline {
    fn for_each_input(&self, f: &mut impl FnMut(NodeId)) {
        f(self.coordinate);
        for v in &self.values {
            if let SplineValue::Spline(s) = v {
                s.for_each_input(f);
            }
        }
    }
}

/// Every density function a generator needs, with its noises built for
/// one seed.
pub struct Graph {
    pub nodes: Vec<Node>,
    pub noises: Vec<PairedGradientNoise>,
    pub blended: Vec<Blended>,
    /// Which axes each node's value depends on, as bits: x 1, y 2, z 4.
    pub axes: Vec<u8>,
    /// Conservative `(min, max)` interval bounds for each node, used to
    /// short-circuit `min` and `max` branches when one side dominates.
    pub bounds: Vec<(f32, f32)>,
}

pub const AXIS_X: u8 = 1;
pub const AXIS_Y: u8 = 2;
pub const AXIS_Z: u8 = 4;

/// Structural identity for deduplicating identical inline density nodes.
#[derive(PartialEq, Eq, Hash)]
enum NodeKey {
    Constant(u32),
    Gradient(u8, i32, u32, u32, u32, u32),
    Noise(u32, u64, u64, Option<[NodeId; 2]>),
    ShiftA(u32),
    ShiftB(u32),
    Blended(u32),
    Binary(u8, NodeId, NodeId),
    MulConst(NodeId, u32),
    Unary(u8, NodeId),
    Clamp(NodeId, u32, u32),
    Lerp(NodeId, NodeId, NodeId),
    RangeChoice(NodeId, u32, u32, NodeId, NodeId),
    Upscale(NodeId, [i32; 3]),
    Cache(NodeId),
}

fn node_key(node: &Node) -> Option<NodeKey> {
    Some(match node {
        Node::Constant(c) => NodeKey::Constant(c.to_bits()),
        Node::Gradient(g) => NodeKey::Gradient(
            g.axis as u8,
            g.from,
            g.from_value.to_bits(),
            g.slope.to_bits(),
            g.low.to_bits(),
            g.high.to_bits(),
        ),
        Node::Noise {
            noise,
            xz_scale,
            y_scale,
            shift,
        } => NodeKey::Noise(*noise, xz_scale.to_bits(), y_scale.to_bits(), *shift),
        Node::ShiftA(n) => NodeKey::ShiftA(*n),
        Node::ShiftB(n) => NodeKey::ShiftB(*n),
        Node::Blended(b) => NodeKey::Blended(*b),
        Node::Binary(op, a, b) => NodeKey::Binary(*op as u8, *a, *b),
        Node::MulConst(a, c) => NodeKey::MulConst(*a, c.to_bits()),
        Node::Unary(op, a) => NodeKey::Unary(*op as u8, *a),
        Node::Clamp(a, lo, hi) => NodeKey::Clamp(*a, lo.to_bits(), hi.to_bits()),
        Node::Lerp {
            alpha,
            first,
            second,
        } => NodeKey::Lerp(*alpha, *first, *second),
        Node::RangeChoice {
            input,
            min,
            max,
            inside,
            outside,
        } => NodeKey::RangeChoice(*input, min.to_bits(), max.to_bits(), *inside, *outside),
        Node::Upscale { input, cells } => NodeKey::Upscale(*input, *cells),
        Node::Cache(a) => NodeKey::Cache(*a),
        Node::IntervalSelect { .. } | Node::Spline(_) | Node::FindTopSurface { .. } => return None,
    })
}

/// Turns density function JSON into a [`Graph`].
pub struct Builder<'a> {
    functions: &'a serde_json::Map<String, Value>,
    noise_params: &'a serde_json::Map<String, Value>,
    random: WorldRandom,
    graph: Graph,
    named: HashMap<String, NodeId>,
    noise_ids: HashMap<String, u32>,
    dedup: HashMap<NodeKey, NodeId>,
}

impl<'a> Builder<'a> {
    pub fn new(
        functions: &'a serde_json::Map<String, Value>,
        noise_params: &'a serde_json::Map<String, Value>,
        random: WorldRandom,
    ) -> Self {
        Self {
            functions,
            noise_params,
            random,
            graph: Graph {
                nodes: Vec::new(),
                noises: Vec::new(),
                blended: Vec::new(),
                axes: Vec::new(),
                bounds: Vec::new(),
            },
            named: HashMap::new(),
            noise_ids: HashMap::new(),
            dedup: HashMap::new(),
        }
    }

    pub fn finish(self) -> Graph {
        self.graph
    }

    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    fn push(&mut self, node: Node) -> NodeId {
        if let Some(key) = node_key(&node) {
            if let Some(&existing) = self.dedup.get(&key) {
                return existing;
            }
            let axes = self.graph.node_axes(&node);
            let bounds = self.graph.node_bounds(&node);
            let id = self.graph.nodes.len() as NodeId;
            self.graph.nodes.push(node);
            self.graph.axes.push(axes);
            self.graph.bounds.push(bounds);
            self.dedup.insert(key, id);
            return id;
        }
        let axes = self.graph.node_axes(&node);
        let bounds = self.graph.node_bounds(&node);
        self.graph.nodes.push(node);
        self.graph.axes.push(axes);
        self.graph.bounds.push(bounds);
        (self.graph.nodes.len() - 1) as NodeId
    }

    pub(crate) fn noise(&mut self, name: &str) -> Result<u32, String> {
        if let Some(&id) = self.noise_ids.get(name) {
            return Ok(id);
        }
        let json = self
            .noise_params
            .get(name)
            .ok_or_else(|| format!("unknown noise {name}"))?;
        let params: NoiseParams = crate::data::noise_params(json)?;
        let noise = self.random.noise(name, &params);
        self.graph.noises.push(noise);
        let id = (self.graph.noises.len() - 1) as u32;
        self.noise_ids.insert(name.to_owned(), id);
        Ok(id)
    }

    /// Builds a function from its JSON, which may be a constant, a reference
    /// to a named function or an inline definition.
    pub fn build(&mut self, json: &Value) -> Result<NodeId, String> {
        match json {
            Value::Number(n) => Ok(self.push(Node::Constant(n.as_f64().unwrap() as f32))),
            Value::String(name) => self.named(name),
            Value::Object(object) => self.inline(object),
            _ => Err(format!("not a density function: {json}")),
        }
    }

    pub fn named(&mut self, name: &str) -> Result<NodeId, String> {
        if let Some(&id) = self.named.get(name) {
            return Ok(id);
        }
        let json = self
            .functions
            .get(name)
            .ok_or_else(|| format!("unknown density function {name}"))?;
        let id = self.build(json)?;
        self.named.insert(name.to_owned(), id);
        Ok(id)
    }

    fn inline(&mut self, o: &serde_json::Map<String, Value>) -> Result<NodeId, String> {
        let kind = o["type"]
            .as_str()
            .ok_or("density function without a type")?;
        let kind = kind.strip_prefix("minecraft:").unwrap_or(kind);
        let field = |name: &str| o.get(name).ok_or_else(|| format!("{kind} without {name}"));
        let float = |name: &str| -> Result<f32, String> {
            Ok(field(name)?
                .as_f64()
                .ok_or_else(|| format!("{kind}.{name} isn't a number"))? as f32)
        };
        let double = |name: &str| -> Result<f64, String> {
            field(name)?
                .as_f64()
                .ok_or_else(|| format!("{kind}.{name} isn't a number"))
        };
        let int = |name: &str| -> Result<i32, String> {
            Ok(field(name)?
                .as_i64()
                .ok_or_else(|| format!("{kind}.{name} isn't an integer"))? as i32)
        };
        let node = match kind {
            "constant" => Node::Constant(float("argument")?),
            "gradient" => {
                let axis = match field("axis")?.as_str() {
                    Some("x") => Axis::X,
                    Some("y") => Axis::Y,
                    Some("z") => Axis::Z,
                    _ => return Err("bad gradient axis".into()),
                };
                if let Some(mode) = o.get("mode").and_then(Value::as_str)
                    && mode != "clamp"
                {
                    return Err(format!("gradient mode {mode} isn't supported yet"));
                }
                let (from, to) = (int("from_coordinate")?, int("to_coordinate")?);
                let (from_value, to_value) = (float("from_value")?, float("to_value")?);
                Node::Gradient(Gradient {
                    axis,
                    from,
                    from_value,
                    slope: (to_value - from_value) / (to.wrapping_sub(from)) as f32,
                    low: from_value.min(to_value),
                    high: from_value.max(to_value),
                })
            }
            "noise" => {
                let noise = self.noise(field("noise")?.as_str().ok_or("bad noise name")?)?;
                let shift = match (o.get("shift_x"), o.get("shift_z")) {
                    (None, None) => None,
                    (x, z) => {
                        let zero = Value::from(0.0);
                        let x = self.build(x.unwrap_or(&zero))?;
                        let z = self.build(z.unwrap_or(&zero))?;
                        Some([x, z])
                    }
                };
                Node::Noise {
                    noise,
                    xz_scale: double("xz_scale")?,
                    y_scale: double("y_scale")?,
                    shift,
                }
            }
            "shift_a" => Node::ShiftA(self.noise(field("noise")?.as_str().ok_or("bad noise")?)?),
            "shift_b" => Node::ShiftB(self.noise(field("noise")?.as_str().ok_or("bad noise")?)?),
            "old_blended_noise" => {
                let params = BlendedParams {
                    xz_scale: double("xz_scale")?,
                    y_scale: double("y_scale")?,
                    xz_factor: double("xz_factor")?,
                    y_factor: double("y_factor")?,
                    smear_scale_multiplier: double("smear_scale_multiplier")?,
                };
                let blended = self.random.blended(params);
                self.graph.blended.push(blended);
                Node::Blended((self.graph.blended.len() - 1) as u32)
            }
            "add" | "sub" | "mul" | "div" | "min" | "max" => {
                let left = self.build(field("left")?)?;
                let right = self.build(field("right")?)?;
                let op = match kind {
                    "add" => Binary::Add,
                    "sub" => Binary::Sub,
                    "mul" => Binary::Mul,
                    "div" => Binary::Div,
                    "min" => Binary::Min,
                    _ => Binary::Max,
                };
                match (op, self.constant(right)) {
                    (Binary::Div, Some(c)) => Node::MulConst(left, (1.0 / f64::from(c)) as f32),
                    _ => Node::Binary(op, left, right),
                }
            }
            "abs" | "square" | "cube" | "half_negative" | "quarter_negative" | "squeeze"
            | "negate" => {
                let input = self.build(field("input")?)?;
                let op = match kind {
                    "abs" => Unary::Abs,
                    "square" => Unary::Square,
                    "cube" => Unary::Cube,
                    "half_negative" => Unary::HalfNegative,
                    "quarter_negative" => Unary::QuarterNegative,
                    "squeeze" => Unary::Squeeze,
                    _ => Unary::Negate,
                };
                Node::Unary(op, input)
            }
            "clamp" => Node::Clamp(self.build(field("input")?)?, float("min")?, float("max")?),
            "lerp" => {
                let alpha = self.build(field("alpha")?)?;
                let first = self.build(field("first")?)?;
                let second = self.build(field("second")?)?;
                // A constant alpha of 0 or 1 picks a side outright.
                match self.constant(alpha) {
                    Some(0.0) => return Ok(first),
                    Some(1.0) => return Ok(second),
                    _ => Node::Lerp {
                        alpha,
                        first,
                        second,
                    },
                }
            }
            "range_choice" => Node::RangeChoice {
                input: self.build(field("input")?)?,
                min: float("min_inclusive")?,
                max: float("max_exclusive")?,
                inside: self.build(field("when_in_range")?)?,
                outside: self.build(field("when_out_of_range")?)?,
            },
            "interval_select" => {
                let input = self.build(field("input")?)?;
                let thresholds = field("thresholds")?
                    .as_array()
                    .ok_or("bad thresholds")?
                    .iter()
                    .map(|t| t.as_f64().map(|t| t as f32).ok_or("bad threshold"))
                    .collect::<Result<Box<[f32]>, _>>()?;
                let functions = field("functions")?
                    .as_array()
                    .ok_or("bad functions")?
                    .iter()
                    .map(|f| self.build(f))
                    .collect::<Result<Box<[NodeId]>, _>>()?;
                if functions.len() != thresholds.len() + 1 {
                    return Err("interval_select needs one more function than thresholds".into());
                }
                Node::IntervalSelect {
                    input,
                    thresholds,
                    functions,
                }
            }
            "spline" => Node::Spline(Box::new(self.spline(field("spline")?)?)),
            "upscale" => {
                let cell = |axis: &str| -> Result<i32, String> {
                    let axis = field(axis)?;
                    if axis["mode"] != "interpolate_linear" {
                        return Err(format!("unsupported upscale mode {}", axis["mode"]));
                    }
                    axis["cell_size"]
                        .as_i64()
                        .and_then(|n| i32::try_from(n).ok())
                        .filter(|&n| n > 0)
                        .ok_or_else(|| format!("invalid upscale cell size {axis}"))
                };
                Node::Upscale {
                    cells: [cell("x")?, cell("y")?, cell("z")?],
                    input: self.build(field("input")?)?,
                }
            }
            "cache" => Node::Cache(self.build(field("input")?)?),
            "find_top_surface" => Node::FindTopSurface {
                density: self.build(field("density")?)?,
                upper: self.build(field("upper_bound")?)?,
                lower: int("lower_bound")?,
                cell: int("cell_height")?,
            },
            // Without blending or structures these are fixed.
            "blend_alpha" => Node::Constant(1.0),
            "blend_offset" | "beardifier" => Node::Constant(0.0),
            "blend_density" => return self.build(field("input")?),
            _ => return Err(format!("density function type {kind} isn't supported yet")),
        };
        Ok(self.push(node))
    }

    fn constant(&self, id: NodeId) -> Option<f32> {
        match self.graph.nodes[id as usize] {
            Node::Constant(c) => Some(c),
            _ => None,
        }
    }

    fn spline(&mut self, json: &Value) -> Result<Spline, String> {
        let coordinate = self.build(&json["coordinate"])?;
        let points = json["points"].as_array().ok_or("spline without points")?;
        let mut locations = Vec::new();
        let mut values = Vec::new();
        let mut derivatives = Vec::new();
        for point in points {
            let number = |name: &str| {
                point[name]
                    .as_f64()
                    .map(|v| v as f32)
                    .ok_or_else(|| format!("spline point without {name}"))
            };
            locations.push(number("location")?);
            derivatives.push(number("derivative")?);
            values.push(match &point["value"] {
                Value::Number(n) => SplineValue::Constant(n.as_f64().unwrap() as f32),
                nested => SplineValue::Spline(Box::new(self.spline(nested)?)),
            });
        }
        Ok(Spline {
            coordinate,
            locations: locations.into(),
            values: values.into(),
            derivatives: derivatives.into(),
        })
    }
}

impl Graph {
    fn node_axes(&self, node: &Node) -> u8 {
        let of = |id: &NodeId| self.axes[*id as usize];
        match node {
            Node::Constant(_) => 0,
            Node::Gradient(g) => match g.axis {
                Axis::X => AXIS_X,
                Axis::Y => AXIS_Y,
                Axis::Z => AXIS_Z,
            },
            Node::Noise { y_scale, shift, .. } => {
                let y = if *y_scale == 0.0 { 0 } else { AXIS_Y };
                AXIS_X | AXIS_Z | y | shift.map_or(0, |[a, b]| of(&a) | of(&b))
            }
            Node::ShiftA(_) | Node::ShiftB(_) => AXIS_X | AXIS_Z,
            Node::Blended(_) => AXIS_X | AXIS_Y | AXIS_Z,
            Node::Binary(_, a, b) => of(a) | of(b),
            Node::MulConst(a, _) | Node::Unary(_, a) | Node::Clamp(a, _, _) | Node::Cache(a) => {
                of(a)
            }
            Node::Lerp {
                alpha,
                first,
                second,
            } => of(alpha) | of(first) | of(second),
            Node::RangeChoice {
                input,
                inside,
                outside,
                ..
            } => of(input) | of(inside) | of(outside),
            Node::IntervalSelect {
                input, functions, ..
            } => functions.iter().fold(of(input), |a, f| a | of(f)),
            Node::Spline(spline) => self.spline_axes(spline),
            Node::Upscale { input, .. } => of(input),
            // It searches along y, but its answer is per column.
            Node::FindTopSurface { density, upper, .. } => (of(density) | of(upper)) & !AXIS_Y,
        }
    }

    fn spline_axes(&self, spline: &Spline) -> u8 {
        spline
            .values
            .iter()
            .fold(self.axes[spline.coordinate as usize], |a, v| match v {
                SplineValue::Constant(_) => a,
                SplineValue::Spline(s) => a | self.spline_axes(s),
            })
    }

    fn node_bounds(&self, node: &Node) -> (f32, f32) {
        const ANY: (f32, f32) = (f32::NEG_INFINITY, f32::INFINITY);
        let of = |id: NodeId| self.bounds[id as usize];
        let widen = |(lo, hi): (f32, f32)| -> (f32, f32) {
            if lo.is_finite() && hi.is_finite() {
                (lo.next_down(), hi.next_up())
            } else {
                ANY
            }
        };
        match node {
            Node::Constant(c) => (*c, *c),
            Node::Gradient(g) => (g.low, g.high),
            Node::Noise { noise, .. } => {
                let m = self.noises[*noise as usize].max_abs();
                (-m, m)
            }
            Node::ShiftA(noise) | Node::ShiftB(noise) => {
                let m = self.noises[*noise as usize].max_abs() * 4.0;
                widen((-m, m))
            }
            // Each blended octave is bounded by 1.501 and weights sum to 65535 / 65536.
            Node::Blended(_) => (-1.51, 1.51),
            Node::Binary(op, a, b) => {
                let (al, ah) = of(*a);
                let (bl, bh) = of(*b);
                match op {
                    Binary::Add => widen((al + bl, ah + bh)),
                    Binary::Sub => widen((al - bh, ah - bl)),
                    Binary::Mul => {
                        if !(al.is_finite() && ah.is_finite() && bl.is_finite() && bh.is_finite()) {
                            return ANY;
                        }
                        let ps = [al * bl, al * bh, ah * bl, ah * bh];
                        let lo = ps.into_iter().fold(f32::INFINITY, f32::min);
                        let hi = ps.into_iter().fold(f32::NEG_INFINITY, f32::max);
                        widen((lo, hi))
                    }
                    Binary::Div => ANY,
                    Binary::Min => (al.min(bl), ah.min(bh)),
                    Binary::Max => (al.max(bl), ah.max(bh)),
                }
            }
            Node::MulConst(a, c) => {
                let (al, ah) = of(*a);
                if !(al.is_finite() && ah.is_finite()) {
                    return ANY;
                }
                let (p0, p1) = (al * c, ah * c);
                widen((p0.min(p1), p0.max(p1)))
            }
            Node::Unary(op, a) => {
                let (al, ah) = of(*a);
                match op {
                    Unary::Abs => {
                        if al >= 0.0 {
                            (al, ah)
                        } else if ah <= 0.0 {
                            (-ah, -al)
                        } else {
                            (0.0, (-al).max(ah))
                        }
                    }
                    Unary::Square => {
                        if !(al.is_finite() && ah.is_finite()) {
                            return (0.0, f32::INFINITY);
                        }
                        let (s0, s1) = (al * al, ah * ah);
                        if al <= 0.0 && ah >= 0.0 {
                            widen((0.0, s0.max(s1)))
                        } else {
                            widen((s0.min(s1), s0.max(s1)))
                        }
                    }
                    Unary::Cube => widen((Unary::Cube.apply(al), Unary::Cube.apply(ah))),
                    Unary::HalfNegative => {
                        widen((Unary::HalfNegative.apply(al), Unary::HalfNegative.apply(ah)))
                    }
                    Unary::QuarterNegative => widen((
                        Unary::QuarterNegative.apply(al),
                        Unary::QuarterNegative.apply(ah),
                    )),
                    Unary::Squeeze => widen((Unary::Squeeze.apply(al), Unary::Squeeze.apply(ah))),
                    Unary::Negate => (-ah, -al),
                }
            }
            Node::Clamp(a, min, max) => {
                let (al, ah) = of(*a);
                (al.clamp(*min, *max), ah.clamp(*min, *max))
            }
            Node::Lerp {
                alpha,
                first,
                second,
            } => {
                let (tl, th) = of(*alpha);
                if tl >= 0.0 && th <= 1.0 {
                    let (al, ah) = of(*first);
                    let (bl, bh) = of(*second);
                    widen((al.min(bl), ah.max(bh)))
                } else {
                    ANY
                }
            }
            Node::RangeChoice {
                inside, outside, ..
            } => {
                let (il, ih) = of(*inside);
                let (ol, oh) = of(*outside);
                (il.min(ol), ih.max(oh))
            }
            Node::IntervalSelect { functions, .. } => {
                let mut lo = f32::INFINITY;
                let mut hi = f32::NEG_INFINITY;
                for &f in functions {
                    let (fl, fh) = of(f);
                    lo = lo.min(fl);
                    hi = hi.max(fh);
                }
                (lo, hi)
            }
            Node::Upscale { input, .. } => widen(of(*input)),
            Node::Cache(a) => of(*a),
            Node::Spline(_) | Node::FindTopSurface { .. } => ANY,
        }
    }

    /// The value of `id` at a block, as vanilla's `mode` path would give it.
    pub fn sample(&self, id: NodeId, p: [i32; 3], mode: Mode) -> f32 {
        self.eval(id, p, mode, None)
    }

    /// As [`Self::sample`], remembering column-only values in `memo`, which
    /// must only ever be used with the one `mode`.
    pub fn sample_with(&self, id: NodeId, p: [i32; 3], mode: Mode, memo: &Memo) -> f32 {
        self.eval(id, p, mode, Some(memo))
    }

    /// Specialised `Mode::Volume` evaluation with an always-present [`Memo`],
    /// avoiding `Option` and `Mode` checks in the hot lattice-corner path.
    #[inline]
    pub(crate) fn sample_volume(&self, id: NodeId, p: [i32; 3], memo: &Memo) -> f32 {
        self.eval_volume(id, p, memo)
    }

    /// Pre-evaluates 2D shifted climate noises (`ShiftA`, `ShiftB`, and
    /// `y_scale == 0` `Node::Noise`) across `coords` in 8-wide AVX2 batches,
    /// populating `memo` directly for any uncached `(x, z)` columns.
    pub(crate) fn prefill_2d_noises(&self, roots: &[NodeId], coords: &[(i32, i32)], memo: &Memo) {
        if coords.is_empty() {
            return;
        }
        // Collect unique 2D noise roots (stripping `Cache` wrappers) and any
        // `ShiftA` / `ShiftB` nodes they depend on.
        let mut shifts = [0 as NodeId; 8];
        let mut shift_len = 0usize;
        let mut noises = [(0 as NodeId, 0 as NodeId); 8];
        let mut noise_len = 0usize;
        for &root in roots {
            let mut id = root;
            while let Node::Cache(inner) = self.nodes[id as usize] {
                id = inner;
            }
            if let Node::Noise { y_scale, shift, .. } = self.nodes[id as usize]
                && y_scale == 0.0
                && memo.slot(root, [0, 0, 0]).is_some()
            {
                if let Some([sx, sz]) = shift {
                    for s in [sx, sz] {
                        if memo.slot(s, [0, 0, 0]).is_some()
                            && !shifts[..shift_len].contains(&s)
                            && shift_len < shifts.len()
                        {
                            shifts[shift_len] = s;
                            shift_len += 1;
                        }
                    }
                }
                if noise_len < noises.len() && !noises[..noise_len].iter().any(|&(r, _)| r == root)
                {
                    noises[noise_len] = (root, id);
                    noise_len += 1;
                }
            }
        }

        let mut miss = [(0i32, 0i32); 36];
        for &s in &shifts[..shift_len] {
            let mut inner = s;
            while let Node::Cache(next) = self.nodes[inner as usize] {
                inner = next;
            }
            let (is_a, noise_idx) = match self.nodes[inner as usize] {
                Node::ShiftA(n) => (true, n as usize),
                Node::ShiftB(n) => (false, n as usize),
                _ => continue,
            };
            let mut n = 0usize;
            for &(x, z) in coords {
                let Some(slot) = memo.slot(s, [x, 0, z]) else {
                    continue;
                };
                let (cx, cz, _) = slot.get();
                if (cx != x || cz != z) && n < miss.len() {
                    miss[n] = (x, z);
                    n += 1;
                }
            }
            let noise = &self.noises[noise_idx];
            let mut i = 0;
            while i < n {
                let take = (n - i).min(8);
                let mut a = [0.0f64; 8];
                let mut b = [0.0f64; 8];
                for k in 0..8 {
                    let (x, z) = miss[i + k.min(take - 1)];
                    if is_a {
                        a[k] = f64::from(x) * 0.25;
                        b[k] = f64::from(z) * 0.25;
                    } else {
                        a[k] = f64::from(z) * 0.25;
                        b[k] = f64::from(x) * 0.25;
                    }
                }
                let vals = if is_a {
                    noise.sample_xz_8(a, b)
                } else {
                    noise.sample_xy_8(a, b)
                };
                for (k, &(x, z)) in miss[i..i + take].iter().enumerate() {
                    let v = vals[k] * 4.0;
                    if let Some(slot) = memo.slot(s, [x, 0, z]) {
                        slot.set((x, z, v));
                    }
                    if inner != s
                        && let Some(slot) = memo.slot(inner, [x, 0, z])
                    {
                        slot.set((x, z, v));
                    }
                }
                i += take;
            }
        }

        for &(root, id) in &noises[..noise_len] {
            let Node::Noise {
                noise: noise_idx,
                xz_scale,
                shift,
                ..
            } = self.nodes[id as usize]
            else {
                continue;
            };
            let mut n = 0usize;
            for &(x, z) in coords {
                let Some(slot) = memo.slot(root, [x, 0, z]) else {
                    continue;
                };
                let (cx, cz, _) = slot.get();
                if (cx != x || cz != z) && n < miss.len() {
                    miss[n] = (x, z);
                    n += 1;
                }
            }
            let noise = &self.noises[noise_idx as usize];
            let mut i = 0;
            while i < n {
                let take = (n - i).min(8);
                let mut xs = [0.0f64; 8];
                let mut zs = [0.0f64; 8];
                for k in 0..8 {
                    let (x, z) = miss[i + k.min(take - 1)];
                    let mut nx = f64::from(x) * xz_scale;
                    let mut nz = f64::from(z) * xz_scale;
                    if let Some([sx, sz]) = shift {
                        nx += f64::from(self.eval(sx, [x, 0, z], Mode::Point, Some(memo)));
                        nz += f64::from(self.eval(sz, [x, 0, z], Mode::Point, Some(memo)));
                    }
                    xs[k] = nx;
                    zs[k] = nz;
                }
                let vals = noise.sample_xz_8(xs, zs);
                for (k, &(x, z)) in miss[i..i + take].iter().enumerate() {
                    let v = vals[k];
                    if let Some(slot) = memo.slot(root, [x, 0, z]) {
                        slot.set((x, z, v));
                    }
                    if id != root
                        && let Some(slot) = memo.slot(id, [x, 0, z])
                    {
                        slot.set((x, z, v));
                    }
                }
                i += take;
            }
        }
    }

    /// Evaluates `id` at eight vertical heights for a fixed `(x, z)` in
    /// `Mode::Volume`, batching 3D Perlin and blended noises across all eight
    /// lanes and evaluating 2D subgraphs once per column.
    pub(crate) fn sample_volume_8y(
        &self,
        id: NodeId,
        x: i32,
        z: i32,
        ys: [i32; 8],
        memo: &Memo,
    ) -> [f32; 8] {
        let mut cache = Cache8::default();
        self.eval_volume_8y(id, x, z, ys, memo, &mut cache)
    }

    fn eval_volume_8y(
        &self,
        id: NodeId,
        x: i32,
        z: i32,
        ys: [i32; 8],
        memo: &Memo,
        cache: &mut Cache8,
    ) -> [f32; 8] {
        if self.axes[id as usize] & AXIS_Y == 0 {
            return [self.eval_volume(id, [x, ys[0], z], memo); 8];
        }
        match &self.nodes[id as usize] {
            Node::Constant(c) => [*c; 8],
            Node::Gradient(g) => ys.map(|y| g.at(y)),
            Node::Noise {
                noise,
                xz_scale,
                y_scale,
                shift,
            } => {
                if shift.is_none() {
                    return self.noises[*noise as usize]
                        .sample_scaled_8y(x, z, ys, *xz_scale, *y_scale);
                }
                let [sx, sz] = shift.unwrap();
                let svx = self.eval_volume_8y(sx, x, z, ys, memo, cache);
                let svz = self.eval_volume_8y(sz, x, z, ys, memo, cache);
                let fx = f64::from(x) * xz_scale;
                let fz = f64::from(z) * xz_scale;
                std::array::from_fn(|k| {
                    let nx = fx + f64::from(svx[k]);
                    let ny = f64::from(ys[k]) * y_scale;
                    let nz = fz + f64::from(svz[k]);
                    self.noises[*noise as usize].sample(nx, ny, nz)
                })
            }
            Node::ShiftA(_) | Node::ShiftB(_) => {
                // Both depend only on X and Z, so the `AXIS_Y == 0` guard above handles them.
                [self.eval_volume(id, [x, ys[0], z], memo); 8]
            }
            Node::Blended(b) => self.blended[*b as usize].sample_8y(x, z, ys),
            Node::Binary(op, a, b) => {
                let va = self.eval_volume_8y(*a, x, z, ys, memo, cache);
                match op {
                    Binary::Mul => {
                        if va.iter().all(|&v| v == 0.0) {
                            return [0.0; 8];
                        }
                        let vb = self.eval_volume_8y(*b, x, z, ys, memo, cache);
                        std::array::from_fn(|k| if va[k] == 0.0 { 0.0 } else { va[k] * vb[k] })
                    }
                    Binary::Min => {
                        let b_min = self.bounds[*b as usize].0;
                        let mut mask = 0u8;
                        for (k, &v) in va.iter().enumerate() {
                            if v >= b_min || v.is_nan() {
                                mask |= 1u8 << k;
                            }
                        }
                        if mask == 0 {
                            return va;
                        }
                        let mut out = va;
                        if mask.count_ones() <= 2 {
                            for k in 0..8 {
                                if (mask >> k) & 1 != 0 {
                                    out[k] = out[k].min(self.eval_volume(*b, [x, ys[k], z], memo));
                                }
                            }
                        } else {
                            let vb = self.eval_volume_8y(*b, x, z, ys, memo, cache);
                            for k in 0..8 {
                                if (mask >> k) & 1 != 0 {
                                    out[k] = out[k].min(vb[k]);
                                }
                            }
                        }
                        out
                    }
                    Binary::Max => {
                        let b_max = self.bounds[*b as usize].1;
                        let mut mask = 0u8;
                        for (k, &v) in va.iter().enumerate() {
                            if v <= b_max || v.is_nan() {
                                mask |= 1u8 << k;
                            }
                        }
                        if mask == 0 {
                            return va;
                        }
                        let mut out = va;
                        if mask.count_ones() <= 2 {
                            for k in 0..8 {
                                if (mask >> k) & 1 != 0 {
                                    out[k] = out[k].max(self.eval_volume(*b, [x, ys[k], z], memo));
                                }
                            }
                        } else {
                            let vb = self.eval_volume_8y(*b, x, z, ys, memo, cache);
                            for k in 0..8 {
                                if (mask >> k) & 1 != 0 {
                                    out[k] = out[k].max(vb[k]);
                                }
                            }
                        }
                        out
                    }
                    Binary::Add => {
                        let vb = self.eval_volume_8y(*b, x, z, ys, memo, cache);
                        std::array::from_fn(|k| va[k] + vb[k])
                    }
                    Binary::Sub => {
                        let vb = self.eval_volume_8y(*b, x, z, ys, memo, cache);
                        std::array::from_fn(|k| va[k] - vb[k])
                    }
                    Binary::Div => {
                        let vb = self.eval_volume_8y(*b, x, z, ys, memo, cache);
                        std::array::from_fn(|k| va[k] / vb[k])
                    }
                }
            }
            Node::MulConst(a, c) => self
                .eval_volume_8y(*a, x, z, ys, memo, cache)
                .map(|v| v * c),
            Node::Unary(op, a) => self
                .eval_volume_8y(*a, x, z, ys, memo, cache)
                .map(|v| op.apply(v)),
            Node::Clamp(a, min, max) => self
                .eval_volume_8y(*a, x, z, ys, memo, cache)
                .map(|v| v.clamp(*min, *max)),
            Node::Lerp {
                alpha,
                first,
                second,
            } => {
                let vt = self.eval_volume_8y(*alpha, x, z, ys, memo, cache);
                let mut first_mask = 0u8;
                let mut second_mask = 0u8;
                for (k, &t) in vt.iter().enumerate() {
                    if t != 1.0 {
                        first_mask |= 1u8 << k;
                    }
                    if t != 0.0 {
                        second_mask |= 1u8 << k;
                    }
                }
                if second_mask == 0 {
                    return self.eval_volume_8y(*first, x, z, ys, memo, cache);
                }
                if first_mask == 0 {
                    return self.eval_volume_8y(*second, x, z, ys, memo, cache);
                }
                let vf = if first_mask.count_ones() <= 2 {
                    let mut arr = [0.0f32; 8];
                    for k in 0..8 {
                        if (first_mask >> k) & 1 != 0 {
                            arr[k] = self.eval_volume(*first, [x, ys[k], z], memo);
                        }
                    }
                    arr
                } else {
                    self.eval_volume_8y(*first, x, z, ys, memo, cache)
                };
                let vs = if second_mask.count_ones() <= 2 {
                    let mut arr = [0.0f32; 8];
                    for k in 0..8 {
                        if (second_mask >> k) & 1 != 0 {
                            arr[k] = self.eval_volume(*second, [x, ys[k], z], memo);
                        }
                    }
                    arr
                } else {
                    self.eval_volume_8y(*second, x, z, ys, memo, cache)
                };
                std::array::from_fn(|k| {
                    let t = vt[k];
                    if t == 0.0 {
                        vf[k]
                    } else if t == 1.0 {
                        vs[k]
                    } else {
                        vf[k] + t * (vs[k] - vf[k])
                    }
                })
            }
            Node::RangeChoice {
                input,
                min,
                max,
                inside,
                outside,
            } => {
                let vi = self.eval_volume_8y(*input, x, z, ys, memo, cache);
                let mut in_mask = 0u8;
                for (k, &v) in vi.iter().enumerate() {
                    if v >= *min && v < *max {
                        in_mask |= 1u8 << k;
                    }
                }
                if in_mask == 0xFF {
                    return self.eval_volume_8y(*inside, x, z, ys, memo, cache);
                }
                if in_mask == 0 {
                    return self.eval_volume_8y(*outside, x, z, ys, memo, cache);
                }
                let out_mask = !in_mask;
                let mut out = [0.0f32; 8];
                if in_mask.count_ones() <= 2 {
                    for k in 0..8 {
                        if (in_mask >> k) & 1 != 0 {
                            out[k] = self.eval_volume(*inside, [x, ys[k], z], memo);
                        }
                    }
                } else {
                    let vin = self.eval_volume_8y(*inside, x, z, ys, memo, cache);
                    for k in 0..8 {
                        if (in_mask >> k) & 1 != 0 {
                            out[k] = vin[k];
                        }
                    }
                }
                if out_mask.count_ones() <= 2 {
                    for k in 0..8 {
                        if (out_mask >> k) & 1 != 0 {
                            out[k] = self.eval_volume(*outside, [x, ys[k], z], memo);
                        }
                    }
                } else {
                    let vout = self.eval_volume_8y(*outside, x, z, ys, memo, cache);
                    for k in 0..8 {
                        if (out_mask >> k) & 1 != 0 {
                            out[k] = vout[k];
                        }
                    }
                }
                out
            }
            Node::IntervalSelect {
                input,
                thresholds,
                functions,
            } => {
                let vi = self.eval_volume_8y(*input, x, z, ys, memo, cache);
                let buckets = vi.map(|v| thresholds.iter().take_while(|&&t| v >= t).count());
                let first = buckets[0];
                if buckets.iter().all(|&b| b == first) {
                    return self.eval_volume_8y(functions[first], x, z, ys, memo, cache);
                }
                let mut out = [0.0f32; 8];
                let mut handled = 0u8;
                for k in 0..8 {
                    if (handled >> k) & 1 != 0 {
                        continue;
                    }
                    let b = buckets[k];
                    let mut group = 0u8;
                    for (j, &bj) in buckets.iter().enumerate().skip(k) {
                        if bj == b {
                            group |= 1u8 << j;
                        }
                    }
                    handled |= group;
                    if group.count_ones() <= 2 {
                        for j in k..8 {
                            if (group >> j) & 1 != 0 {
                                out[j] = self.eval_volume(functions[b], [x, ys[j], z], memo);
                            }
                        }
                    } else {
                        let vals = self.eval_volume_8y(functions[b], x, z, ys, memo, cache);
                        for j in k..8 {
                            if (group >> j) & 1 != 0 {
                                out[j] = vals[j];
                            }
                        }
                    }
                }
                out
            }
            Node::Cache(a) => {
                if let Some(vals) = cache.get(id) {
                    return vals;
                }
                let vals = self.eval_volume_8y(*a, x, z, ys, memo, cache);
                cache.insert(id, vals);
                vals
            }
            Node::Spline(_) | Node::Upscale { .. } | Node::FindTopSurface { .. } => {
                ys.map(|y| self.eval_volume(id, [x, y, z], memo))
            }
        }
    }

    #[inline(always)]
    fn eval_volume(&self, id: NodeId, p: [i32; 3], memo: &Memo) -> f32 {
        if let Some(slot) = memo.slot(id, p) {
            let (x, z, v) = slot.get();
            if x == p[0] && z == p[2] {
                return v;
            }
            let v = self.compute_volume(id, p, memo);
            slot.set((p[0], p[2], v));
            return v;
        }
        self.compute_volume(id, p, memo)
    }

    fn compute_volume(&self, id: NodeId, p: [i32; 3], memo: &Memo) -> f32 {
        let [x, y, z] = p;
        match &self.nodes[id as usize] {
            Node::Constant(c) => *c,
            Node::Gradient(g) => g.at(g.axis.pick(p)),
            Node::Noise {
                noise,
                xz_scale,
                y_scale,
                shift,
            } => {
                if shift.is_none() {
                    return self.noises[*noise as usize].sample_scaled(p, *xz_scale, *y_scale);
                }
                let [sx, sz] = shift.unwrap();
                let nx = f64::from(x) * xz_scale + f64::from(self.eval_volume(sx, p, memo));
                let ny = f64::from(y) * y_scale;
                let nz = f64::from(z) * xz_scale + f64::from(self.eval_volume(sz, p, memo));
                self.noises[*noise as usize].sample(nx, ny, nz)
            }
            Node::ShiftA(noise) => {
                self.noises[*noise as usize].sample(f64::from(x) * 0.25, 0.0, f64::from(z) * 0.25)
                    * 4.0
            }
            Node::ShiftB(noise) => {
                self.noises[*noise as usize].sample(f64::from(z) * 0.25, f64::from(x) * 0.25, 0.0)
                    * 4.0
            }
            Node::Blended(b) => self.blended[*b as usize].sample(x, y, z),
            Node::Binary(op, a, b) => {
                let a = self.eval_volume(*a, p, memo);
                match op {
                    Binary::Mul if a == 0.0 => return 0.0,
                    Binary::Min if a < self.bounds[*b as usize].0 => return a,
                    Binary::Max if a > self.bounds[*b as usize].1 => return a,
                    _ => {}
                }
                op.apply(a, self.eval_volume(*b, p, memo))
            }
            Node::MulConst(a, c) => self.eval_volume(*a, p, memo) * c,
            Node::Unary(op, a) => op.apply(self.eval_volume(*a, p, memo)),
            Node::Clamp(a, min, max) => self.eval_volume(*a, p, memo).clamp(*min, *max),
            Node::Lerp {
                alpha,
                first,
                second,
            } => {
                let t = self.eval_volume(*alpha, p, memo);
                lerp_exact(
                    t,
                    || self.eval_volume(*first, p, memo),
                    || self.eval_volume(*second, p, memo),
                )
            }
            Node::RangeChoice {
                input,
                min,
                max,
                inside,
                outside,
            } => {
                let v = self.eval_volume(*input, p, memo);
                let pick = if v >= *min && v < *max {
                    inside
                } else {
                    outside
                };
                self.eval_volume(*pick, p, memo)
            }
            Node::IntervalSelect {
                input,
                thresholds,
                functions,
            } => {
                let v = self.eval_volume(*input, p, memo);
                let index = thresholds.iter().take_while(|&&t| v >= t).count();
                self.eval_volume(functions[index], p, memo)
            }
            Node::Spline(spline) => self.spline_volume(spline, p, memo),
            Node::Upscale { input, cells } => {
                self.interpolate(id, *input, p, *cells, Mode::Volume, Some(memo))
            }
            Node::Cache(a) => match memo.point(id) {
                Some(cell) => {
                    let (pos, tag, v) = cell.get();
                    if pos == p && tag == Mode::VOLUME_TAG {
                        v
                    } else {
                        let v = self.eval_volume(*a, p, memo);
                        cell.set((p, Mode::VOLUME_TAG, v));
                        v
                    }
                }
                None => self.eval_volume(*a, p, memo),
            },
            Node::FindTopSurface {
                density,
                upper,
                lower,
                cell,
            } => {
                let top = self.eval_volume(*upper, p, memo).floor() as i32;
                let mut y = top.div_euclid(*cell) * cell;
                while y >= *lower {
                    if self.eval_volume(*density, [x, y, z], memo) > 0.0 {
                        return y as f32;
                    }
                    y -= cell;
                }
                *lower as f32
            }
        }
    }

    fn spline_volume(&self, spline: &Spline, p: [i32; 3], memo: &Memo) -> f32 {
        let x = self.eval_volume(spline.coordinate, p, memo);
        let value = |i: usize| match &spline.values[i] {
            SplineValue::Constant(c) => *c,
            SplineValue::Spline(s) => self.spline_volume(s, p, memo),
        };
        let locations = &spline.locations;
        let last = locations.len() - 1;
        let at = locations.iter().rposition(|&l| l <= x);
        match at {
            None => value(0) + spline.derivatives[0] * (x - locations[0]),
            Some(i) if i == last => value(last) + spline.derivatives[last] * (x - locations[last]),
            Some(i) => {
                let (l0, l1) = (locations[i], locations[i + 1]);
                let (v0, v1) = (value(i), value(i + 1));
                let (d0, d1) = (spline.derivatives[i], spline.derivatives[i + 1]);
                let span = l1 - l0;
                let t = (x - l0) / span;
                let rise = v1 - v0;
                let a = d0 * span - rise;
                let b = -d1 * span + rise;
                (v0 + t * rise) + (t * (1.0 - t)) * (a + t * (b - a))
            }
        }
    }

    #[inline]
    fn eval(&self, id: NodeId, p: [i32; 3], mode: Mode, memo: Option<&Memo>) -> f32 {
        if let Some(memo) = memo
            && let Some(slot) = memo.slot(id, p)
        {
            let (x, z, v) = slot.get();
            if x == p[0] && z == p[2] {
                return v;
            }
            let v = self.compute(id, p, mode, Some(memo));
            slot.set((p[0], p[2], v));
            return v;
        }
        self.compute(id, p, mode, memo)
    }

    fn compute(&self, id: NodeId, p: [i32; 3], mode: Mode, memo: Option<&Memo>) -> f32 {
        let [x, y, z] = p;
        match &self.nodes[id as usize] {
            Node::Constant(c) => *c,
            Node::Gradient(g) => g.at(g.axis.pick(p)),
            Node::Noise {
                noise,
                xz_scale,
                y_scale,
                shift,
            } => {
                if shift.is_none() && mode.is_volume() {
                    return self.noises[*noise as usize].sample_scaled(p, *xz_scale, *y_scale);
                }
                let (mut nx, ny, mut nz) = (
                    f64::from(x) * xz_scale,
                    f64::from(y) * y_scale,
                    f64::from(z) * xz_scale,
                );
                if let Some([sx, sz]) = shift {
                    nx += f64::from(self.eval(*sx, p, mode, memo));
                    nz += f64::from(self.eval(*sz, p, mode, memo));
                }
                self.noises[*noise as usize].sample(nx, ny, nz)
            }
            Node::ShiftA(noise) => {
                self.noises[*noise as usize].sample(f64::from(x) * 0.25, 0.0, f64::from(z) * 0.25)
                    * 4.0
            }
            Node::ShiftB(noise) => {
                self.noises[*noise as usize].sample(f64::from(z) * 0.25, f64::from(x) * 0.25, 0.0)
                    * 4.0
            }
            Node::Blended(b) => self.blended[*b as usize].sample(x, y, z),
            Node::Binary(op, a, b) => {
                let a = self.eval(*a, p, mode, memo);
                match op {
                    Binary::Mul if a == 0.0 => return 0.0,
                    Binary::Min if a < self.bounds[*b as usize].0 => return a,
                    Binary::Max if a > self.bounds[*b as usize].1 => return a,
                    _ => {}
                }
                op.apply(a, self.eval(*b, p, mode, memo))
            }
            Node::MulConst(a, c) => self.eval(*a, p, mode, memo) * c,
            Node::Unary(op, a) => op.apply(self.eval(*a, p, mode, memo)),
            Node::Clamp(a, min, max) => self.eval(*a, p, mode, memo).clamp(*min, *max),
            Node::Lerp {
                alpha,
                first,
                second,
            } => {
                let t = self.eval(*alpha, p, mode, memo);
                lerp_exact(
                    t,
                    || self.eval(*first, p, mode, memo),
                    || self.eval(*second, p, mode, memo),
                )
            }
            Node::RangeChoice {
                input,
                min,
                max,
                inside,
                outside,
            } => {
                let v = self.eval(*input, p, mode, memo);
                let pick = if v >= *min && v < *max {
                    inside
                } else {
                    outside
                };
                self.eval(*pick, p, mode, memo)
            }
            Node::IntervalSelect {
                input,
                thresholds,
                functions,
            } => {
                let v = self.eval(*input, p, mode, memo);
                let index = thresholds.iter().take_while(|&&t| v >= t).count();
                self.eval(functions[index], p, mode, memo)
            }
            Node::Spline(spline) => self.spline(spline, p, mode, memo),
            Node::Upscale { input, cells } => self.interpolate(id, *input, p, *cells, mode, memo),
            Node::Cache(a) => match memo.and_then(|m| m.point(id)) {
                Some(cell) => {
                    let tag = mode.tag();
                    let (pos, cached_tag, v) = cell.get();
                    if pos == p && cached_tag == tag {
                        v
                    } else {
                        let v = self.eval(*a, p, mode, memo);
                        cell.set((p, tag, v));
                        v
                    }
                }
                None => self.eval(*a, p, mode, memo),
            },
            Node::FindTopSurface {
                density,
                upper,
                lower,
                cell,
            } => {
                let top = self.eval(*upper, p, mode, memo).floor() as i32;
                let mut y = top.div_euclid(*cell) * cell;
                while y >= *lower {
                    if self.eval(*density, [x, y, z], mode, memo) > 0.0 {
                        return y as f32;
                    }
                    y -= cell;
                }
                *lower as f32
            }
        }
    }

    fn spline(&self, spline: &Spline, p: [i32; 3], mode: Mode, memo: Option<&Memo>) -> f32 {
        let x = self.eval(spline.coordinate, p, mode, memo);
        self.spline_at(spline, x, p, mode, memo)
    }

    fn spline_at(
        &self,
        spline: &Spline,
        x: f32,
        p: [i32; 3],
        mode: Mode,
        memo: Option<&Memo>,
    ) -> f32 {
        let value = |i: usize| match &spline.values[i] {
            SplineValue::Constant(c) => *c,
            SplineValue::Spline(s) => self.spline(s, p, mode, memo),
        };
        let locations = &spline.locations;
        let last = locations.len() - 1;
        // The last point at or below x, if any.
        let at = locations.iter().rposition(|&l| l <= x);
        match at {
            None => value(0) + spline.derivatives[0] * (x - locations[0]),
            Some(i) if i == last => value(last) + spline.derivatives[last] * (x - locations[last]),
            Some(i) => {
                let (l0, l1) = (locations[i], locations[i + 1]);
                let (v0, v1) = (value(i), value(i + 1));
                let (d0, d1) = (spline.derivatives[i], spline.derivatives[i + 1]);
                let span = l1 - l0;
                let t = (x - l0) / span;
                let rise = v1 - v0;
                let a = d0 * span - rise;
                let b = -d1 * span + rise;
                (v0 + t * rise) + (t * (1.0 - t)) * (a + t * (b - a))
            }
        }
    }

    /// Both paths weight x, then z. Volume samples scale the vertical difference.
    fn interpolate(
        &self,
        id: NodeId,
        input: NodeId,
        p: [i32; 3],
        [cell_x, cell_y, cell_z]: [i32; 3],
        mode: Mode,
        memo: Option<&Memo>,
    ) -> f32 {
        let [x, y, z] = p;
        let (x0, y0, z0) = (
            x.div_euclid(cell_x) * cell_x,
            y.div_euclid(cell_y) * cell_y,
            z.div_euclid(cell_z) * cell_z,
        );
        let corner = |i: i32, j: i32, k: i32| {
            let c = [x0 + i * cell_x, y0 + j * cell_y, z0 + k * cell_z];
            match mode {
                Mode::Chunk(lattices) => lattices.corner(self, id, c),
                _ => None,
            }
            .unwrap_or_else(|| self.eval(input, c, mode, memo))
        };
        let tx = (x - x0) as f32 / cell_x as f32;
        let ty = (y - y0) as f32 / cell_y as f32;
        let tz = (z - z0) as f32 / cell_z as f32;
        let layer = |j| {
            let along_x = |k| weighted(tx, corner(0, j, k), corner(1, j, k));
            weighted(tz, along_x(0), along_x(1))
        };
        let floor = layer(0);
        if y == y0 {
            return floor;
        }
        match mode {
            Mode::Point => weighted(ty, floor, layer(1)),
            Mode::Volume | Mode::Chunk(_) => crate::noise::lerp(ty, floor, layer(1)),
        }
    }
}

#[inline(always)]
pub(crate) fn weighted(t: f32, a: f32, b: f32) -> f32 {
    (1.0 - t) * a + t * b
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::test_util::reference;

    pub fn blob() -> Value {
        serde_json::from_str(crate::bake::worldgen_json()).unwrap()
    }

    /// Every overworld density function at the points `density.txt` sampled
    /// one block at a time.
    #[test]
    fn points_match_vanilla() {
        let Some(text) = reference("density.txt") else {
            return;
        };
        let blob = blob();
        let mut graphs: HashMap<i64, Builder> = HashMap::new();
        let mut checked = 0;
        let mut wrong = Vec::new();
        for line in text.lines() {
            let (head, expected) = line.split_once(" : ").unwrap();
            let w: Vec<&str> = head.split(' ').collect();
            let seed: i64 = w[1].parse().unwrap();
            let builder = graphs.entry(seed).or_insert_with(|| {
                Builder::new(
                    blob["density_function"].as_object().unwrap(),
                    blob["noise"].as_object().unwrap(),
                    WorldRandom::xoroshiro(seed),
                )
            });
            let id = match builder.named(w[2]) {
                Ok(id) => id,
                Err(e) => panic!("{}: {e}", w[2]),
            };
            let p = [
                w[3].parse().unwrap(),
                w[4].parse().unwrap(),
                w[5].parse().unwrap(),
            ];
            let value = builder.graph().sample(id, p, Mode::Point);
            if format!("{:x}", value.to_bits()) != expected {
                wrong.push(format!("{line} ours {:x} ({value})", value.to_bits()));
            }
            checked += 1;
        }
        assert!(
            wrong.is_empty(),
            "{} of {checked} wrong:\n{}",
            wrong.len(),
            wrong[..wrong.len().min(20)].join("\n")
        );
    }

    /// Whole chunk volumes from `volumes.txt`, through the volume path.
    #[test]
    fn volumes_match_vanilla() {
        let Some(text) = reference("volumes.txt") else {
            return;
        };
        let dir = crate::test_util::reference_dir().unwrap();
        let blob = blob();
        for line in text.lines() {
            let (head, file) = line.split_once(" : ").unwrap();
            let w: Vec<&str> = head.split(' ').collect();
            let seed: i64 = w[1].parse().unwrap();
            let (cx, cz): (i32, i32) = (w[3].parse().unwrap(), w[4].parse().unwrap());
            let mut builder = Builder::new(
                blob["density_function"].as_object().unwrap(),
                blob["noise"].as_object().unwrap(),
                WorldRandom::xoroshiro(seed),
            );
            let id = builder.named(w[2]).unwrap();
            let graph = builder.finish();
            let bytes = std::fs::read(dir.join(file)).unwrap();
            let lattice = Lattices::new(&graph, &[id], cx, cz);
            let memo = Memo::new(&graph);
            let values: Vec<u32> = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| u32::from_be_bytes(*b))
                .collect();
            let mut wrong = 0;
            let mut first = None;
            // Volume order: z, then x, then y fastest.
            for z in 0..16 {
                for x in 0..16 {
                    for y in 0..384 {
                        let expected = values[((z * 16 + x) * 384 + y) as usize];
                        let p = [cx * 16 + x, y - 64, cz * 16 + z];
                        let ours = graph
                            .sample_with(id, p, Mode::Chunk(&lattice), &memo)
                            .to_bits();
                        if ours != expected {
                            wrong += 1;
                            first.get_or_insert((p, ours, expected));
                        }
                    }
                }
            }
            assert_eq!(wrong, 0, "{line}: first {first:?}");
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn fill_squeezed_cells_avx2_matches_scalar() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        let layers: Vec<f32> = [
            -100.0, -1.5, -1.0, -0.5, -0.0, 0.0, 0.25, 0.5, 1.0, 1.5, 100.0, -1.0e-30, 1.0e-30,
            -0.9999999, 0.9999999, 0.1234567, -0.8765432,
        ]
        .into_iter()
        .collect();
        let n_cells = layers.len() - 1;
        let mut scalar = vec![0.0f32; n_cells * 8];
        for c in 0..n_cells {
            let floor = layers[c];
            let diff = layers[c + 1] - floor;
            scalar[c * 8] = Unary::Squeeze.apply(floor);
            for i in 1..8 {
                let v = floor + (i as f32 * 0.125) * diff;
                scalar[c * 8 + i] = Unary::Squeeze.apply(v);
            }
        }
        let mut simd = vec![0.0f32; n_cells * 8];
        // SAFETY: `is_x86_feature_detected!("avx2")` was checked above.
        #[allow(unsafe_code)]
        unsafe {
            fill_squeezed_cells_avx2(&mut simd, 0, |i| layers[i]);
        }
        for i in 0..scalar.len() {
            assert_eq!(
                simd[i].to_bits(),
                scalar[i].to_bits(),
                "mismatch at {i}: simd={} ({:08x}) vs scalar={} ({:08x})",
                simd[i],
                simd[i].to_bits(),
                scalar[i],
                scalar[i].to_bits(),
            );
        }
    }
}

#[cfg(test)]
mod debug {
    use super::*;

    /// For working things out against the harness probe: reads lines of
    /// `seed json x y z` from the file `GLOWBERRY_PROBE` and prints our point
    /// value of each as float bits.
    #[test]
    #[ignore]
    fn probe_points() {
        let Some(path) = std::env::var_os("GLOWBERRY_PROBE") else {
            return;
        };
        let blob = tests::blob();
        for line in std::fs::read_to_string(path).unwrap().lines() {
            let mut w = line.splitn(2, ' ');
            let seed: i64 = w.next().unwrap().parse().unwrap();
            let rest = w.next().unwrap();
            let (json, coords) = rest.rsplit_once('}').map_or_else(
                || {
                    let (j, c) = rest.split_once(' ').unwrap();
                    (j.to_owned(), c.to_owned())
                },
                |(j, c)| (format!("{j}}}"), c.to_owned()),
            );
            let mut builder = Builder::new(
                blob["density_function"].as_object().unwrap(),
                blob["noise"].as_object().unwrap(),
                WorldRandom::xoroshiro(seed),
            );
            let id = builder
                .build(&serde_json::from_str(&json).unwrap())
                .unwrap();
            let p: Vec<i32> = coords
                .split_whitespace()
                .map(|v| v.parse().unwrap())
                .collect();
            let mode = if std::env::var_os("GLOWBERRY_PROBE_VOLUME").is_some() {
                Mode::Volume
            } else {
                Mode::Point
            };
            let v = builder.graph().sample(id, [p[0], p[1], p[2]], mode);
            println!("{:x}", v.to_bits());
        }
    }
}
