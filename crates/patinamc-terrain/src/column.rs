//! Sampling a density function down a whole column at once.
//!
//! The volume path of vanilla works block by block, but nothing it does at
//! one height depends on another, so a column can be worked out node by node
//! instead: each node runs over all 384 heights in a tight loop the compiler
//! can vectorise, rather than the whole tree being walked once per block.
//! Every element goes through the same operations in the same order as
//! [`Graph::sample`] would apply, so the values are identical.

use crate::{
    density::{AXIS_Y, Binary, Graph, Lattices, Memo, Mode, Node, NodeId},
    generator::{HEIGHT, MIN_Y},
};

pub const LEN: usize = HEIGHT as usize;

/// One value per block of a column, from the bottom up.
pub type Values = [f32; LEN];

/// Which blocks of a column a value is wanted for. Elsewhere a pass may
/// leave anything.
pub type Mask = [bool; LEN];

/// Every block.
pub const ALL: Mask = [true; LEN];

/// Spare buffers, so evaluating a tree allocates only as deep as it goes,
/// and only the first time.
#[derive(Default)]
pub struct Buffers {
    // Boxed so handing one out moves a pointer, not 1.5 KiB.
    #[expect(clippy::vec_box)]
    free: Vec<Box<Values>>,
}

impl Buffers {
    pub fn take(&mut self) -> Box<Values> {
        self.free.pop().unwrap_or_else(|| Box::new([0.0; LEN]))
    }

    pub fn give(&mut self, buffer: Box<Values>) {
        self.free.push(buffer);
    }
}

/// What a column pass needs: the chunk's lattices, focused on the column,
/// and a memo for the volume path.
pub struct Column<'a> {
    pub graph: &'a Graph,
    pub lattices: &'a Lattices,
    pub memo: &'a Memo,
    pub x: i32,
    pub z: i32,
}

impl Column<'_> {
    fn mode(&self) -> Mode<'_> {
        Mode::Chunk(self.lattices)
    }

    fn point(&self, id: NodeId, y: i32) -> f32 {
        self.graph
            .sample_with(id, [self.x, y, self.z], self.mode(), self.memo)
    }

    /// Fills `out` with node `id`'s value at each height `mask` wants.
    pub fn eval(&self, id: NodeId, out: &mut Values, mask: &Mask, buffers: &mut Buffers) {
        let graph = self.graph;
        if graph.axes[id as usize] & AXIS_Y == 0 {
            out.fill(self.point(id, MIN_Y));
            return;
        }
        match &graph.nodes[id as usize] {
            Node::Gradient(g) => {
                for (i, v) in out.iter_mut().enumerate() {
                    *v = g.at(MIN_Y + i as i32);
                }
            }
            Node::Interpolated { .. } if self.lattices.copy_column(id, out) => {}
            Node::Binary(op, a, b) => {
                self.eval(*a, out, mask, buffers);
                let mut right = buffers.take();
                // A product with nothing on the left never looks right.
                let right_mask: Mask = if matches!(op, Binary::Mul) {
                    std::array::from_fn(|i| mask[i] && out[i] != 0.0)
                } else {
                    *mask
                };
                self.eval(*b, &mut right, &right_mask, buffers);
                match op {
                    Binary::Mul => {
                        for (v, r) in out.iter_mut().zip(right.iter()) {
                            *v = if *v == 0.0 { 0.0 } else { *v * r };
                        }
                    }
                    op => {
                        for (v, r) in out.iter_mut().zip(right.iter()) {
                            *v = op.apply(*v, *r);
                        }
                    }
                }
                buffers.give(right);
            }
            Node::MulConst(a, c) => {
                self.eval(*a, out, mask, buffers);
                out.iter_mut().for_each(|v| *v *= c);
            }
            Node::Unary(op, a) => {
                self.eval(*a, out, mask, buffers);
                out.iter_mut().for_each(|v| *v = op.apply(*v));
            }
            Node::Clamp(a, min, max) => {
                self.eval(*a, out, mask, buffers);
                out.iter_mut().for_each(|v| *v = v.clamp(*min, *max));
            }
            Node::Cache(a) => self.eval(*a, out, mask, buffers),
            Node::Lerp {
                alpha,
                first,
                second,
            } => {
                self.eval(*alpha, out, mask, buffers);
                let mut a = buffers.take();
                let mut b = buffers.take();
                // All the way along never looks at the start.
                let first_mask: Mask = std::array::from_fn(|i| mask[i] && out[i] != 1.0);
                self.eval(*first, &mut a, &first_mask, buffers);
                self.eval(*second, &mut b, mask, buffers);
                for ((t, a), b) in out.iter_mut().zip(a.iter()).zip(b.iter()) {
                    *t = if *t == 1.0 { *b } else { a + *t * (b - a) };
                }
                buffers.give(a);
                buffers.give(b);
            }
            Node::RangeChoice {
                input,
                min,
                max,
                inside,
                outside,
            } => {
                self.eval(*input, out, mask, buffers);
                let choices = [*inside, *outside];
                let pick = |v: f32| usize::from(!(v >= *min && v < *max));
                self.choose(out, mask, &choices, pick, buffers);
            }
            Node::IntervalSelect {
                input,
                thresholds,
                functions,
            } => {
                self.eval(*input, out, mask, buffers);
                let pick = |v: f32| thresholds.iter().take_while(|&&t| v >= t).count();
                self.choose(out, mask, functions, pick, buffers);
            }
            _ => {
                for (i, v) in out.iter_mut().enumerate() {
                    if mask[i] {
                        *v = self.point(id, MIN_Y + i as i32);
                    }
                }
            }
        }
    }

    /// Replaces each input in `out` by the value of the choice `pick` makes
    /// for it. Each choice is worked out over the column only if some
    /// height picks it.
    fn choose(
        &self,
        out: &mut Values,
        mask: &Mask,
        choices: &[NodeId],
        pick: impl Fn(f32) -> usize,
        buffers: &mut Buffers,
    ) {
        let mut picks = [u8::MAX; LEN];
        for ((p, v), wanted) in picks.iter_mut().zip(out.iter()).zip(mask) {
            if *wanted {
                *p = pick(*v) as u8;
            }
        }
        let mut values = buffers.take();
        for (c, &id) in choices.iter().enumerate() {
            let chosen: Mask = std::array::from_fn(|i| usize::from(picks[i]) == c);
            if !chosen.contains(&true) {
                continue;
            }
            self.eval(id, &mut values, &chosen, buffers);
            for ((v, wanted), value) in out.iter_mut().zip(&chosen).zip(values.iter()) {
                if *wanted {
                    *v = *value;
                }
            }
        }
        buffers.give(values);
    }
}
