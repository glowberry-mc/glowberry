//! Density functions evaluated one column at a time, so a pass pays for
//! a node once across many heights and skips branches the column never takes.

use crate::{
    density::{AXIS_Y, Binary, Graph, Lattices, Memo, Mode, Node, NodeId},
    generator::{HEIGHT, MIN_Y},
};

pub const LEN: usize = HEIGHT as usize;

/// One value per block of a column, from the bottom up.
pub type Values = [f32; LEN];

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

/// What a column pass needs: the chunk's lattices and a memo for the volume path.
pub struct Column<'a> {
    pub graph: &'a Graph,
    pub lattices: &'a Lattices,
    pub memo: &'a Memo,
    pub x: i32,
    pub z: i32,
}

impl Column<'_> {
    fn point(&self, id: NodeId, y: i32) -> f32 {
        self.graph.sample_with(
            id,
            [self.x, y, self.z],
            Mode::Chunk(self.lattices),
            self.memo,
        )
    }

    pub fn eval(&self, id: NodeId, out: &mut Values, buffers: &mut Buffers) {
        self.eval_span(id, 0, out, &[true; LEN], buffers);
    }

    /// As [`Self::eval`] for the blocks from `bottom` up only, for a
    /// generator that fills less than the overworld's height.
    pub fn eval_from(&self, id: NodeId, bottom: i32, out: &mut [f32], buffers: &mut Buffers) {
        let start = (bottom - MIN_Y) as usize;
        self.eval_span(id, start, out, &[true; LEN][..out.len()], buffers);
    }

    /// Fills the slice starting `start` blocks above the world's bottom.
    /// A branch visits only the span from its first wanted block to its last.
    fn eval_span(
        &self,
        id: NodeId,
        start: usize,
        out: &mut [f32],
        mask: &[bool],
        buffers: &mut Buffers,
    ) {
        let graph = self.graph;
        if graph.axes[id as usize] & AXIS_Y == 0 {
            out.fill(self.point(id, MIN_Y));
            return;
        }
        let bottom = MIN_Y + start as i32;
        match &graph.nodes[id as usize] {
            Node::Gradient(g) => {
                for (i, v) in out.iter_mut().enumerate() {
                    *v = g.at(bottom + i as i32);
                }
            }
            Node::Interpolated { .. }
                if self.lattices.fill_column(id, [self.x, self.z], start, out) => {}
            Node::Binary(op, a, b) => {
                self.eval_span(*a, start, out, mask, buffers);
                let mut right = buffers.take();
                if matches!(op, Binary::Mul) {
                    let mut wanted = [false; LEN];
                    let wanted = &mut wanted[..out.len()];
                    for ((wanted, &v), &requested) in wanted.iter_mut().zip(out.iter()).zip(mask) {
                        *wanted = requested && v != 0.0;
                    }
                    self.eval_span(*b, start, &mut right[..out.len()], wanted, buffers);
                    combine(out, &right[..], |a, b| if a == 0.0 { 0.0 } else { a * b });
                } else {
                    self.eval_span(*b, start, &mut right[..out.len()], mask, buffers);
                    match op {
                        Binary::Add => combine(out, &right[..], |a, b| a + b),
                        Binary::Sub => combine(out, &right[..], |a, b| a - b),
                        Binary::Div => combine(out, &right[..], |a, b| a / b),
                        Binary::Min => combine(out, &right[..], f32::min),
                        Binary::Max => combine(out, &right[..], f32::max),
                        Binary::Mul => unreachable!(),
                    }
                }
                buffers.give(right);
            }
            Node::MulConst(a, c) => {
                self.eval_span(*a, start, out, mask, buffers);
                out.iter_mut().for_each(|v| *v *= c);
            }
            Node::Unary(op, a) => {
                self.eval_span(*a, start, out, mask, buffers);
                out.iter_mut().for_each(|v| *v = op.apply(*v));
            }
            Node::Clamp(a, min, max) => {
                self.eval_span(*a, start, out, mask, buffers);
                out.iter_mut().for_each(|v| *v = v.clamp(*min, *max));
            }
            Node::Cache(a) => self.eval_span(*a, start, out, mask, buffers),
            Node::Lerp {
                alpha,
                first,
                second,
            } => {
                self.eval_span(*alpha, start, out, mask, buffers);
                let mut a = buffers.take();
                let mut b = buffers.take();
                // All the way along never looks at the start.
                let mut wanted = [false; LEN];
                let wanted = &mut wanted[..out.len()];
                for ((wanted, &t), &requested) in wanted.iter_mut().zip(out.iter()).zip(mask) {
                    *wanted = requested && t != 1.0;
                }
                self.eval_span(*first, start, &mut a[..out.len()], wanted, buffers);
                self.eval_span(*second, start, &mut b[..out.len()], mask, buffers);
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
                self.eval_span(*input, start, out, mask, buffers);
                let pick = |v: f32| usize::from(!(v >= *min && v < *max));
                self.choose(start, out, mask, &[*inside, *outside], pick, buffers);
            }
            Node::IntervalSelect {
                input,
                thresholds,
                functions,
            } => {
                self.eval_span(*input, start, out, mask, buffers);
                let pick = |v: f32| thresholds.iter().take_while(|&&t| v >= t).count();
                self.choose(start, out, mask, functions, pick, buffers);
            }
            _ => {
                for (i, (v, &wanted)) in out.iter_mut().zip(mask).enumerate() {
                    if wanted {
                        *v = self.point(id, bottom + i as i32);
                    }
                }
            }
        }
    }

    /// Replaces each wanted input with the value of the choice it makes.
    fn choose(
        &self,
        start: usize,
        out: &mut [f32],
        mask: &[bool],
        choices: &[NodeId],
        pick: impl Fn(f32) -> usize,
        buffers: &mut Buffers,
    ) {
        let mut picks = [u8::MAX; LEN];
        let picks = &mut picks[..out.len()];
        for ((p, &v), &wanted) in picks.iter_mut().zip(out.iter()).zip(mask) {
            if wanted {
                *p = pick(v) as u8;
            }
        }
        let mut values = None;
        let mut chosen = [false; LEN];
        for (choice, &id) in choices.iter().enumerate() {
            let choice = choice as u8;
            if let Node::Constant(value) = self.graph.nodes[id as usize] {
                for (v, &picked) in out.iter_mut().zip(picks.iter()) {
                    if picked == choice {
                        *v = value;
                    }
                }
                continue;
            }
            let Some(first) = picks.iter().position(|&p| p == choice) else {
                continue;
            };
            let end = picks.iter().rposition(|&p| p == choice).unwrap() + 1;
            let chosen = &mut chosen[first..end];
            for (wanted, &picked) in chosen.iter_mut().zip(&picks[first..end]) {
                *wanted = picked == choice;
            }
            let values = values.get_or_insert_with(|| buffers.take());
            let values = &mut values[..chosen.len()];
            self.eval_span(id, start + first, values, chosen, buffers);
            for ((v, wanted), &value) in out[first..end].iter_mut().zip(chosen).zip(values.iter()) {
                if *wanted {
                    *v = value;
                }
            }
        }
        if let Some(values) = values {
            buffers.give(values);
        }
    }
}

fn combine(out: &mut [f32], right: &[f32], op: impl Fn(f32, f32) -> f32) {
    for (a, &b) in out.iter_mut().zip(right) {
        *a = op(*a, b);
    }
}
