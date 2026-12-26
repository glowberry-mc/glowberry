//! Questions vanilla answers from block shapes: whether a face can hold
//! something up, and whether a block counts as solid.

use glowberry_data::{
    Aabb, BlockState,
    property::{Axis, Direction},
};
use smallvec::{SmallVec, smallvec};

use super::DirectionExt;

/// How much of a face must be covered to hold something up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    /// The whole face, for most attachments.
    Full,
    /// A small square in the middle, for torches, lanterns and the like.
    Centre,
    /// A ring around the edge, for rails and redstone.
    Rim,
}

/// A rectangle in a face's plane, in sixteenths.
type Rect = [f64; 4];

/// Whether `boxes` (a block's support shape) can support something on `face`.
pub fn face_supports(boxes: &[Aabb], face: Direction, support: Support) -> bool {
    // Nothing holds nothing up and a whole cube holds anything: most checks
    // end here, without slicing the shape.
    match boxes {
        [] => return false,
        [cube] if cube.min == [0.0; 3] && cube.max == [1.0; 3] => return true,
        _ => {}
    }
    let axis = match face.axis() {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    };
    // Vanilla slices the shape just inside the face.
    let at = if face.step()[axis] > 0 {
        0.9999999
    } else {
        1.0e-7
    };
    let (u, v) = match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    let slice: Vec<Rect> = boxes
        .iter()
        .filter(|b| b.min[axis] <= at && at < b.max[axis])
        .map(|b| [b.min[u], b.min[v], b.max[u], b.max[v]].map(|c| c * 16.0))
        .collect();
    let full: Rect = [0.0, 0.0, 16.0, 16.0];
    match support {
        Support::Full => covers(&slice, &[full]),
        // Vanilla tests a 2 by 2 column 10 high, so on the sides it is taller than wide.
        Support::Centre if axis == 1 => covers(&slice, &[[7.0, 7.0, 9.0, 9.0]]),
        Support::Centre => {
            let rect = if u == 1 {
                [0.0, 7.0, 10.0, 9.0]
            } else {
                [7.0, 0.0, 9.0, 10.0]
            };
            covers(&slice, &[rect])
        }
        // The block minus a 12 wide column: a ring from above, the whole face from the sides.
        Support::Rim if axis == 1 => covers(
            &slice,
            &[
                [0.0, 0.0, 16.0, 2.0],
                [0.0, 14.0, 16.0, 16.0],
                [0.0, 0.0, 2.0, 16.0],
                [14.0, 0.0, 16.0, 16.0],
            ],
        ),
        Support::Rim => covers(&slice, &[full]),
    }
}

/// Whether two collision faces leave no opening for fluid between the blocks.
pub fn seals_face(from: BlockState, to: BlockState, direction: Direction) -> bool {
    let axis = match direction.axis() {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    };
    let (u, v) = match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    let near = 1.0e-7;
    let far = 1.0 - near;
    let samples = if direction.step()[axis] > 0 {
        [far, near]
    } else {
        [near, far]
    };
    // Keep common partial faces inline during fluid searches. More complex
    // shapes, such as cauldrons, can still spill to the heap.
    let mut partial = SmallVec::<[Rect; 4]>::new();
    for (state, sample) in [from, to].into_iter().zip(samples) {
        for b in state.data().collision.boxes() {
            if b.min[axis] <= sample && sample < b.max[axis] {
                if b.min[u] <= near && b.min[v] <= near && b.max[u] >= far && b.max[v] >= far {
                    return true;
                }
                partial.push([b.min[u], b.min[v], b.max[u], b.max[v]]);
            }
        }
    }
    partial.len() > 1 && covers(&partial, &[[0.0, 0.0, 1.0, 1.0]])
}

/// Whether the union of `shape` covers every rectangle in `test`.
pub fn covers(shape: &[Rect], test: &[Rect]) -> bool {
    test.iter().all(|t| {
        // Split the test rectangle on every shape edge inside it, then check each cell's centre.
        let mut us: SmallVec<[f64; 8]> = smallvec![t[0], t[2]];
        let mut vs: SmallVec<[f64; 8]> = smallvec![t[1], t[3]];
        for s in shape {
            us.extend([s[0], s[2]].into_iter().filter(|&c| c > t[0] && c < t[2]));
            vs.extend([s[1], s[3]].into_iter().filter(|&c| c > t[1] && c < t[3]));
        }
        us.sort_by(f64::total_cmp);
        vs.sort_by(f64::total_cmp);
        us.windows(2).filter(|w| w[0] < w[1]).all(|uw| {
            let cu = (uw[0] + uw[1]) / 2.0;
            vs.windows(2).filter(|w| w[0] < w[1]).all(|vw| {
                let cv = (vw[0] + vw[1]) / 2.0;
                shape
                    .iter()
                    .any(|s| s[0] <= cu && cu <= s[2] && s[1] <= cv && cv <= s[3])
            })
        })
    })
}

/// Frames and paintings also hang from the side of a redstone diode's thin base.
pub fn supports_wall_entity(state: BlockState, face: Direction) -> bool {
    let upright = matches!(face, Direction::Up | Direction::Down);
    state.data().is_solid() || !upright && super::redstone::is_diode(state)
}

/// Vanilla's older notion of solid, from the collision shape: big or tall enough.
pub fn solid_by_shape(state: BlockState) -> bool {
    let boxes = state.data().collision.boxes();
    if boxes.is_empty() {
        return false;
    }
    let mut min = [f64::MAX; 3];
    let mut max = [f64::MIN; 3];
    for b in boxes {
        for i in 0..3 {
            min[i] = min[i].min(b.min[i]);
            max[i] = max[i].max(b.max[i]);
        }
    }
    let size = [0, 1, 2].map(|i| max[i] - min[i]);
    (size[0] + size[1] + size[2]) / 3.0 >= 0.7291666666666666 || size[1] >= 1.0
}

/// The face of `boxes` seen from below, as rectangles on the x and z plane.
pub fn bottom_face(boxes: &[Aabb]) -> Vec<Rect> {
    boxes
        .iter()
        .filter(|b| b.min[1] <= 1.0e-7 && 1.0e-7 < b.max[1])
        .map(|b| [b.min[0], b.min[2], b.max[0], b.max[2]].map(|c| c * 16.0))
        .collect()
}

/// Whether the shape is exactly the unit cube, no more and no less.
pub fn is_full_block(boxes: &[Aabb]) -> bool {
    // Underwater bone meal checks every step of each walk through the pool.
    match boxes {
        [] => return false,
        [one] => return one.min == [0.0; 3] && one.max == [1.0; 3],
        _ => {}
    }
    if boxes
        .iter()
        .any(|b| (0..3).any(|i| b.min[i] < 0.0 || b.max[i] > 1.0))
    {
        return false;
    }
    // Split the cube on every box edge, then check each cell's centre.
    let cuts = |axis: usize| {
        let mut cuts = vec![0.0, 1.0];
        for b in boxes {
            cuts.extend([b.min[axis], b.max[axis]]);
        }
        cuts.sort_by(f64::total_cmp);
        cuts.dedup();
        cuts
    };
    let (xs, ys, zs) = (cuts(0), cuts(1), cuts(2));
    let centres =
        |cuts: &[f64]| -> Vec<f64> { cuts.windows(2).map(|w| (w[0] + w[1]) / 2.0).collect() };
    let (xs, ys, zs) = (centres(&xs), centres(&ys), centres(&zs));
    xs.iter().all(|&x| {
        ys.iter().all(|&y| {
            zs.iter().all(|&z| {
                let p = [x, y, z];
                boxes
                    .iter()
                    .any(|b| (0..3).all(|i| b.min[i] <= p[i] && p[i] <= b.max[i]))
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use glowberry_data::{
        block::{CAULDRON, OAK_SLAB},
        property::{SLAB_TYPE, SlabLayer},
    };

    #[test]
    fn fluid_needs_an_opening_through_both_faces() {
        let top = OAK_SLAB.with(SLAB_TYPE, SlabLayer::Top).unwrap();
        assert!(seals_face(OAK_SLAB, top, Direction::East));
        assert!(!seals_face(OAK_SLAB, OAK_SLAB, Direction::East));

        // The upper cauldron's feet leave gaps inside the lower one's rim.
        assert!(!seals_face(CAULDRON, CAULDRON, Direction::Up));
    }
}
