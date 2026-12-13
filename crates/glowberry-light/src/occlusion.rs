//! Whether two touching blocks' faces together close off light.
//!
//! Only states that use their shape for light occlusion (slabs, stairs and
//! the like) take part. Each such shape is sliced on the six faces of the
//! unit cube; two meeting faces block light when together they cover the
//! whole face. Vanilla's occlusion shapes lie on a 1/16 grid, so each face
//! becomes a 16x16 bitmask (`[u64; 4]`), deduplicated into a table built on
//! first use. Shapes off the grid fall back to exact rectangle coverage.

use std::sync::OnceLock;

use glowberry_data::{Aabb, BLOCK_STATE_COUNT, BlockState, BlockStateData, ShapeId};

use crate::engine::Direction;

const EPS: f64 = 1.0e-7;
const FACE_EMPTY: u8 = 0;
const FACE_FULL: u8 = 1;
const FACE_OFF_GRID: u8 = u8::MAX;
const ALL_ONES: [u64; 4] = [u64::MAX; 4];

struct OcclusionTable {
    /// Indexed by `ShapeId.0`, storing one face-mask id per `Direction`.
    faces_by_shape: Box<[[u8; 6]]>,
    /// Deduplicated 16x16 face bitmasks for indices `2..`.
    /// Index 0 is empty and index 1 is full, so entry `id` lives at `id - 2`.
    masks: Box<[[u64; 4]]>,
}

static TABLE: OnceLock<OcclusionTable> = OnceLock::new();

fn table() -> &'static OcclusionTable {
    TABLE.get_or_init(build_table)
}

fn build_table() -> OcclusionTable {
    let mut max_shape = 0usize;
    for id in 0..BLOCK_STATE_COUNT {
        let data = BlockState(id as u16).data();
        if let Some(shape) = blocking_geometry(data) {
            max_shape = max_shape.max(usize::from(shape.0) + 1);
        }
    }

    let mut faces_by_shape = vec![[FACE_EMPTY; 6]; max_shape];
    let mut computed = vec![false; max_shape];
    let mut masks: Vec<[u64; 4]> = Vec::new();

    for id in 0..BLOCK_STATE_COUNT {
        let data = BlockState(id as u16).data();
        let Some(shape) = blocking_geometry(data) else {
            continue;
        };
        let shape_idx = usize::from(shape.0);
        if computed[shape_idx] {
            continue;
        }
        computed[shape_idx] = true;

        let boxes = shape.boxes();
        for dir in Direction::ALL {
            faces_by_shape[shape_idx][dir as usize] = classify_face(boxes, dir, &mut masks);
        }
    }

    OcclusionTable {
        faces_by_shape: faces_by_shape.into_boxed_slice(),
        masks: masks.into_boxed_slice(),
    }
}

/// Projects `boxes` onto the plane of `dir` and encodes the 2D face into a mask id.
fn classify_face(boxes: &[Aabb], dir: Direction, masks: &mut Vec<[u64; 4]>) -> u8 {
    if boxes.is_empty() {
        return FACE_EMPTY;
    }

    let axis = dir.axis();
    let sample = if dir.is_positive() { 1.0 - EPS } else { EPS };
    let (u_axis, v_axis) = face_axes(axis);

    let mut grid = [0u64; 4];
    let mut any_box = false;

    for b in boxes {
        // A box counts for a face if it reaches just inside it along the normal.
        if !(b.min[axis] < sample && sample < b.max[axis]) {
            continue;
        }
        let u0 = b.min[u_axis].clamp(0.0, 1.0);
        let u1 = b.max[u_axis].clamp(0.0, 1.0);
        let v0 = b.min[v_axis].clamp(0.0, 1.0);
        let v1 = b.max[v_axis].clamp(0.0, 1.0);
        if u1 - u0 <= EPS || v1 - v0 <= EPS {
            continue;
        }
        any_box = true;

        let Some(iu0) = to_sixteenth(u0) else {
            return FACE_OFF_GRID;
        };
        let Some(iu1) = to_sixteenth(u1) else {
            return FACE_OFF_GRID;
        };
        let Some(iv0) = to_sixteenth(v0) else {
            return FACE_OFF_GRID;
        };
        let Some(iv1) = to_sixteenth(v1) else {
            return FACE_OFF_GRID;
        };

        let row_bits = (((1u32 << (iu1 - iu0)) - 1) << iu0) as u16;
        for v in iv0..iv1 {
            let word = v >> 2;
            let shift = (v & 3) * 16;
            grid[word] |= u64::from(row_bits) << shift;
        }
    }

    if !any_box || grid == [0u64; 4] {
        return FACE_EMPTY;
    }
    if grid == ALL_ONES {
        return FACE_FULL;
    }
    if let Some(pos) = masks.iter().position(|&m| m == grid) {
        return (pos + 2) as u8;
    }
    if masks.len() + 2 >= usize::from(FACE_OFF_GRID) {
        return FACE_OFF_GRID;
    }
    masks.push(grid);
    (masks.len() + 1) as u8
}

#[inline]
const fn face_axes(normal_axis: usize) -> (usize, usize) {
    match normal_axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    }
}

#[inline]
fn to_sixteenth(coord: f64) -> Option<usize> {
    let scaled = coord * 16.0;
    let rounded = scaled.round();
    if (scaled - rounded).abs() <= 1.0e-5 && (0.0..=16.0).contains(&rounded) {
        Some(rounded as usize)
    } else {
        None
    }
}

/// The geometry that participates in face coverage. Attenuation is handled
/// separately, so a full block like stone can still have no geometry here.
#[inline(always)]
fn blocking_geometry(state: &BlockStateData) -> Option<ShapeId> {
    if state.has_occlusion() && state.uses_light_face_shape() {
        Some(state.occlusion)
    } else {
        None
    }
}

/// Whether `state` has face geometry that can occlude light across a boundary.
#[inline(always)]
pub(crate) fn has_geometry(state: BlockState) -> bool {
    let data = state.data();
    data.has_occlusion() && data.uses_light_face_shape()
}

/// True when putting `new` where `old` was can't change any light: both give
/// off and stop the same light, by level and by shape, and an empty section
/// stays empty.
#[inline]
pub fn lights_alike(old: BlockState, new: BlockState) -> bool {
    let (was, now) = (old.data(), new.data());
    was.light_emission == now.light_emission
        && was.light_block == now.light_block
        && was.is_air() == now.is_air()
        && blocking_geometry(was) == blocking_geometry(now)
}

/// Light cannot cross a boundary when the two faces leave no opening.
#[inline]
pub(crate) fn shared_face_is_closed(
    source: BlockState,
    target: BlockState,
    towards: Direction,
) -> bool {
    let outgoing = blocking_geometry(source.data());
    let incoming = blocking_geometry(target.data());
    if outgoing.is_none() && incoming.is_none() {
        return false;
    }

    let coverage = table();
    let source_face = outgoing.map_or(FACE_EMPTY, |shape| face_code(coverage, shape, towards));
    let target_face = incoming.map_or(FACE_EMPTY, |shape| {
        face_code(coverage, shape, towards.opposite())
    });

    match (source_face, target_face) {
        (FACE_FULL, _) | (_, FACE_FULL) => true,
        (FACE_OFF_GRID, _) | (_, FACE_OFF_GRID) => exact_face_occludes(
            outgoing.map_or(&[][..], ShapeId::boxes),
            incoming.map_or(&[][..], ShapeId::boxes),
            towards,
        ),
        (FACE_EMPTY, _) | (_, FACE_EMPTY) => false,
        (left, right) => {
            let left = coverage.masks[usize::from(left) - 2];
            let right = coverage.masks[usize::from(right) - 2];
            left.into_iter().zip(right).all(|(a, b)| a | b == u64::MAX)
        }
    }
}

#[inline]
fn face_code(tbl: &OcclusionTable, shape: ShapeId, dir: Direction) -> u8 {
    tbl.faces_by_shape
        .get(usize::from(shape.0))
        .map_or(FACE_OFF_GRID, |entry| entry[dir as usize])
}

/// Exact 2D unit-square coverage check for shapes with coordinates off the 1/16 grid.
fn exact_face_occludes(from_boxes: &[Aabb], to_boxes: &[Aabb], dir: Direction) -> bool {
    let axis = dir.axis();
    let (u_axis, v_axis) = face_axes(axis);
    let from_sample = if dir.is_positive() { 1.0 - EPS } else { EPS };
    let to_sample = if dir.is_positive() { EPS } else { 1.0 - EPS };

    let mut rects: Vec<[f64; 4]> = Vec::new();
    let mut us = vec![0.0, 1.0];
    let mut vs = vec![0.0, 1.0];

    for (boxes, sample) in [(from_boxes, from_sample), (to_boxes, to_sample)] {
        for b in boxes {
            if !(b.min[axis] < sample && sample < b.max[axis]) {
                continue;
            }
            let u0 = b.min[u_axis].clamp(0.0, 1.0);
            let u1 = b.max[u_axis].clamp(0.0, 1.0);
            let v0 = b.min[v_axis].clamp(0.0, 1.0);
            let v1 = b.max[v_axis].clamp(0.0, 1.0);
            if u1 - u0 > EPS && v1 - v0 > EPS {
                rects.push([u0, v0, u1, v1]);
                us.push(u0);
                us.push(u1);
                vs.push(v0);
                vs.push(v1);
            }
        }
    }

    if rects.is_empty() {
        return false;
    }

    dedup_coords(&mut us);
    dedup_coords(&mut vs);

    for u_pair in us.windows(2) {
        let u_mid = 0.5 * (u_pair[0] + u_pair[1]);
        for v_pair in vs.windows(2) {
            let v_mid = 0.5 * (v_pair[0] + v_pair[1]);
            let covered = rects
                .iter()
                .any(|r| r[0] <= u_mid && u_mid <= r[2] && r[1] <= v_mid && v_mid <= r[3]);
            if !covered {
                return false;
            }
        }
    }
    true
}

fn dedup_coords(coords: &mut Vec<f64>) {
    coords.sort_by(f64::total_cmp);
    let mut write = 0;
    for read in 0..coords.len() {
        if write == 0 || coords[read] - coords[write - 1] > EPS {
            coords[write] = coords[read];
            write += 1;
        }
    }
    coords.truncate(write);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every pair of distinct occluding shapes, in every direction, against
    /// vanilla's own answer. Runs when `GLOWBERRY_LIGHT_REF` points at the dumps.
    #[test]
    fn face_pairs_match_vanilla() {
        let Some(dir) = std::env::var_os("GLOWBERRY_LIGHT_REF") else {
            return;
        };
        let text = std::fs::read_to_string(std::path::Path::new(&dir).join("occlusion_pairs.txt"))
            .expect("occlusion_pairs.txt");
        let mut lines = text.lines();
        lines.next();
        let states: Vec<BlockState> = lines
            .next()
            .unwrap()
            .split_whitespace()
            .map(|id| BlockState(id.parse().unwrap()))
            .collect();
        let mut wrong = 0;
        for (&from, row) in states.iter().zip(lines) {
            let row = row.as_bytes();
            for (j, &to) in states.iter().enumerate() {
                for (d, dir) in Direction::ALL.into_iter().enumerate() {
                    let expected = row[j * 6 + d] == b'1';
                    if shared_face_is_closed(from, to, dir) != expected {
                        wrong += 1;
                    }
                }
            }
        }
        assert_eq!(wrong, 0, "of {} pairs", states.len() * states.len() * 6);
    }
}
