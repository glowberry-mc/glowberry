//! The transformation of a display. A save can hold it in parts or as a
//! matrix, which is taken apart the way clients expect: a rotation, a scale
//! along the axes and another rotation before it.
//!
//! The decomposition follows McAdams, Selle, Tamstorf, Teran and Sifakis,
//! "Computing the Singular Value Decomposition of 3x3 matrices with minimal
//! branching and elementary floating point operations" (2011).
use glowberry_nbt::{Compound, Tag};

type Quaternion = [f32; 4];
type Matrix = [[f32; 3]; 3];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub translation: [f32; 3],
    pub left: Quaternion,
    pub scale: [f32; 3],
    pub right: Quaternion,
}

const UNTURNED: Quaternion = [0.0, 0.0, 0.0, 1.0];

impl Transform {
    pub const IDENTITY: Self = Self {
        translation: [0.0; 3],
        left: UNTURNED,
        scale: [1.0; 3],
        right: UNTURNED,
    };

    /// Reads all four parts, or sixteen numbers a row at a time.
    pub fn read(tag: &Tag) -> Option<Self> {
        match tag {
            Tag::Compound(parts) => Some(Self {
                translation: numbers(parts.get("translation")?)?,
                left: rotation(parts.get("left_rotation")?)?,
                scale: numbers(parts.get("scale")?)?,
                right: rotation(parts.get("right_rotation")?)?,
            }),
            _ => numbers(tag).map(Self::from_matrix),
        }
    }

    pub fn write(&self) -> Compound {
        let list = |values: &[f32]| values.iter().map(|&n| Tag::Float(n)).collect::<Vec<_>>();
        Compound::new()
            .with("translation", list(&self.translation))
            .with("left_rotation", list(&self.left))
            .with("scale", list(&self.scale))
            .with("right_rotation", list(&self.right))
    }

    fn from_matrix(m: [f32; 16]) -> Self {
        let at = |row: usize, column: usize| m[row * 4 + column] / m[15];
        let (left, scale, right) = decompose(std::array::from_fn(|row| {
            std::array::from_fn(|column| at(row, column))
        }));
        Self {
            translation: std::array::from_fn(|row| at(row, 3)),
            left,
            scale,
            right,
        }
    }
}

fn numbers<const N: usize>(tag: &Tag) -> Option<[f32; N]> {
    let list = tag.as_list().filter(|list| list.len() == N)?;
    let mut out = [0.0; N];
    for (out, value) in out.iter_mut().zip(list) {
        *out = value.as_float()?;
    }
    Some(out)
}

/// Four numbers are scaled to a length of one. An angle about an axis is
/// taken as it is, however long the axis.
fn rotation(tag: &Tag) -> Option<Quaternion> {
    if let Some(turn) = tag.as_compound() {
        let [x, y, z]: [f32; 3] = numbers(turn.get("axis")?)?;
        let (sin, cos) = (turn.float("angle")? * 0.5).sin_cos();
        return Some([x * sin, y * sin, z * sin, cos]);
    }
    Some(normalise(numbers(tag)?))
}

fn normalise(q: Quaternion) -> Quaternion {
    let scale = 1.0 / q.iter().map(|n| n * n).sum::<f32>().sqrt();
    q.map(|n| n * scale)
}

fn multiply([ax, ay, az, aw]: Quaternion, [bx, by, bz, bw]: Quaternion) -> Quaternion {
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

fn product(a: &Matrix, b: &Matrix) -> Matrix {
    std::array::from_fn(|row| {
        std::array::from_fn(|column| (0..3).map(|i| a[row][i] * b[i][column]).sum())
    })
}

fn transpose(a: &Matrix) -> Matrix {
    std::array::from_fn(|row| std::array::from_fn(|column| a[column][row]))
}

fn matrix([x, y, z, w]: Quaternion) -> Matrix {
    [
        [
            w * w + x * x - y * y - z * z,
            2.0 * (x * y - w * z),
            2.0 * (x * z + w * y),
        ],
        [
            2.0 * (x * y + w * z),
            w * w - x * x + y * y - z * z,
            2.0 * (y * z - w * x),
        ],
        [
            2.0 * (x * z - w * y),
            2.0 * (y * z + w * x),
            w * w - x * x - y * y + z * z,
        ],
    ]
}

/// Below this an entry counts as nothing.
const SMALL: f32 = 1.0e-6;

/// Rows to zero an entry between, with the axis that turns them and its sign.
const PAIRS: [(usize, usize, usize, f32); 3] = [(0, 1, 2, 1.0), (0, 2, 1, -1.0), (1, 2, 0, 1.0)];

fn about(axis: usize, sin: f32, cos: f32) -> Quaternion {
    let mut turn = [0.0, 0.0, 0.0, cos];
    turn[axis] = sin;
    turn
}

fn decompose(a: Matrix) -> (Quaternion, [f32; 3], Quaternion) {
    // Jacobi sweeps over the symmetric product find the rotation before.
    let mut s = product(&transpose(&a), &a);
    let mut v = UNTURNED;
    for _ in 0..5 {
        for (p, q, axis, sign) in PAIRS {
            let off = s[p][q];
            let worth_it = off * off >= SMALL;
            // Not a number stops here too.
            if !worth_it {
                continue;
            }
            let (cos, sin) = (2.0 * (s[p][p] - s[q][q]), off);
            let turn = if 5.828_427 * sin * sin < cos * cos {
                let scale = 1.0 / (cos * cos + sin * sin).sqrt();
                about(axis, sign * sin * scale, cos * scale)
            } else {
                // An eighth of a turn, when the exact angle is too far.
                about(axis, sign * 0.382_683_43, 0.923_879_5)
            };
            v = multiply(v, turn);
            let turn = matrix(turn);
            s = product(&product(&transpose(&turn), &s), &turn);
        }
    }
    let v = normalise(v);
    // Givens rotations split what is left into a rotation and the scales.
    let mut b = product(&a, &matrix(v));
    let mut u = UNTURNED;
    for (p, q, axis, sign) in PAIRS {
        let (first, second) = (b[p][p], b[q][p]);
        let length = (first * first + second * second).sqrt();
        let mut sin = if length > SMALL { second } else { 0.0 };
        let mut cos = first.abs() + length.max(SMALL);
        if first < 0.0 {
            std::mem::swap(&mut sin, &mut cos);
        }
        let scale = 1.0 / (cos * cos + sin * sin).sqrt();
        let turn = about(axis, sign * sin * scale, cos * scale);
        u = multiply(u, turn);
        b = product(&transpose(&matrix(turn)), &b);
    }
    // Adding nothing turns a negative zero into a plain one.
    let right = [-v[0] + 0.0, -v[1] + 0.0, -v[2] + 0.0, v[3]];
    (u, [b[0][0], b[1][1], b[2][2]], right)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &[f32], b: &[f32]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 2.0e-6)
    }

    #[test]
    fn takes_a_matrix_apart_as_vanilla_does() {
        #[rustfmt::skip]
        let sheared = [
            1.0, 0.5, 0.25, 4.0,
            0.0, 2.0, 0.5, 5.0,
            0.3, 0.0, 1.5, 6.0,
            0.0, 0.0, 0.0, 1.0,
        ];
        let parts = Transform::from_matrix(sheared);
        assert_eq!(parts.translation, [4.0, 5.0, 6.0]);
        assert!(close(
            &parts.left,
            &[0.194_146_95, 0.121_313_53, -0.149_002_03, 0.961_971_3]
        ));
        assert!(close(
            &parts.scale,
            &[0.899_737_3, 2.227_968_7, 1.459_154_7]
        ));
        assert!(close(
            &parts.right,
            &[-0.253_649_23, -0.175_202_65, 0.056_000_09, 0.949_647_3]
        ));
    }

    #[test]
    fn needs_every_part() {
        let whole = Transform::IDENTITY.write();
        for key in ["translation", "left_rotation", "scale", "right_rotation"] {
            let mut parts = whole.clone();
            assert!(parts.remove(key).is_some());
            assert_eq!(Transform::read(&Tag::compound(parts)), None);
        }
        let read = Transform::read(&Tag::compound(whole));
        assert_eq!(read, Some(Transform::IDENTITY));
    }
}
