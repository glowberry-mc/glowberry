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
        self.eval_span(id, 0, out, None, buffers);
    }

    /// As [`Self::eval`] for the blocks from `bottom` up only, for a
    /// generator that fills less than the overworld's height.
    pub fn eval_from(&self, id: NodeId, bottom: i32, out: &mut [f32], buffers: &mut Buffers) {
        let start = (bottom - MIN_Y) as usize;
        self.eval_span(id, start, out, None, buffers);
    }

    /// Combines an already-evaluated `left` span with `min(out, right)` only
    /// where `mask` is true and `out` can still exceed `right`'s lower bound.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn eval_min_right(
        &self,
        left_id: NodeId,
        right_id: NodeId,
        bottom: i32,
        out: &mut [f32],
        mask: &[bool],
        buffers: &mut Buffers,
    ) {
        let start = (bottom - MIN_Y) as usize;
        let b_min = self.graph.bounds[right_id as usize].0;
        let mut wanted = [false; LEN];
        let wanted = &mut wanted[..out.len()];
        let mut first = usize::MAX;
        let mut end = 0usize;
        if b_min.is_finite() {
            for (i, ((w, &v), &req)) in wanted.iter_mut().zip(out.iter()).zip(mask).enumerate() {
                if req && (v >= b_min || v.is_nan()) {
                    *w = true;
                    first = first.min(i);
                    end = i + 1;
                }
            }
        } else {
            for (i, (w, &req)) in wanted.iter_mut().zip(mask).enumerate() {
                if req {
                    *w = true;
                    first = first.min(i);
                    end = i + 1;
                }
            }
        }
        if first < end {
            self.apply_min_right(left_id, right_id, start, out, wanted, first, end, buffers);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_min_right(
        &self,
        left_id: NodeId,
        right_id: NodeId,
        start: usize,
        out: &mut [f32],
        wanted: &[bool],
        first: usize,
        end: usize,
        buffers: &mut Buffers,
    ) {
        let graph = self.graph;
        // Fast path for `min(a, RangeChoice { input: Upscale, inside: Constant(c), outside })`
        // where `c >= max(a)` (e.g. `min(terrain, noodle)` with `inside = 64.0`):
        // skip cells whose upscale corners are all strictly inside `[min, max)`.
        if let Node::RangeChoice {
            input,
            min,
            max,
            inside,
            outside,
        } = graph.nodes[right_id as usize]
            && let Node::Constant(c) = graph.nodes[inside as usize]
            && c >= graph.bounds[left_id as usize].1
            && matches!(graph.nodes[input as usize], Node::Upscale { .. })
        {
            let len = end - first;
            let mut out_mask = [false; LEN];
            if let Some((of, oe)) = self.lattices.range_choice_out_mask(
                graph,
                input,
                [self.x, self.z],
                start + first,
                &wanted[first..end],
                min,
                max,
                &mut out_mask[..len],
            ) {
                if of < oe {
                    let mut right = buffers.take();
                    let sub_len = oe - of;
                    self.eval_span(
                        outside,
                        start + first + of,
                        &mut right[..sub_len],
                        Some(&out_mask[of..oe]),
                        buffers,
                    );
                    for ((a, &w), &r) in out[first + of..first + oe]
                        .iter_mut()
                        .zip(&out_mask[of..oe])
                        .zip(&right[..sub_len])
                    {
                        if w {
                            *a = a.min(r);
                        }
                    }
                    buffers.give(right);
                }
                return;
            }
        }
        let mut right = buffers.take();
        let len = end - first;
        self.eval_span(
            right_id,
            start + first,
            &mut right[..len],
            Some(&wanted[first..end]),
            buffers,
        );
        for ((a, &w), &r) in out[first..end]
            .iter_mut()
            .zip(&wanted[first..end])
            .zip(&right[..len])
        {
            if w {
                *a = a.min(r);
            }
        }
        buffers.give(right);
    }

    /// Fills the slice starting `start` blocks above the world's bottom.
    /// `mask = None` means every element in `out` is wanted.
    /// A branch visits only the span from its first wanted block to its last.
    fn eval_span(
        &self,
        id: NodeId,
        start: usize,
        out: &mut [f32],
        mask: Option<&[bool]>,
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
            Node::Upscale { .. } => {
                let handled = match mask {
                    None => self
                        .lattices
                        .fill_column_all(graph, id, [self.x, self.z], start, out),
                    Some(m) => {
                        self.lattices
                            .fill_column(graph, id, [self.x, self.z], start, out, m)
                    }
                };
                if handled {
                    return;
                }
                match mask {
                    None => {
                        for (i, v) in out.iter_mut().enumerate() {
                            *v = self.point(id, bottom + i as i32);
                        }
                    }
                    Some(m) => {
                        for (i, (v, &wanted)) in out.iter_mut().zip(m).enumerate() {
                            if wanted {
                                *v = self.point(id, bottom + i as i32);
                            }
                        }
                    }
                }
            }
            Node::Binary(op, a, b) => {
                self.eval_span(*a, start, out, mask, buffers);
                if let Node::Constant(c) = graph.nodes[*b as usize] {
                    match op {
                        Binary::Add => {
                            if c != 0.0 {
                                out.iter_mut().for_each(|v| *v += c);
                            }
                        }
                        Binary::Sub => {
                            if c != 0.0 {
                                out.iter_mut().for_each(|v| *v -= c);
                            }
                        }
                        Binary::Mul => out.iter_mut().for_each(|v| {
                            if *v == 0.0 {
                                *v = 0.0;
                            } else {
                                *v *= c;
                            }
                        }),
                        Binary::Div => out.iter_mut().for_each(|v| *v /= c),
                        Binary::Min => out.iter_mut().for_each(|v| *v = v.min(c)),
                        Binary::Max => out.iter_mut().for_each(|v| *v = v.max(c)),
                    }
                    return;
                }
                match op {
                    Binary::Mul => {
                        let mut wanted = [false; LEN];
                        let wanted = &mut wanted[..out.len()];
                        let mut first = usize::MAX;
                        let mut end = 0;
                        match mask {
                            None => {
                                for (i, (w, &v)) in wanted.iter_mut().zip(out.iter()).enumerate() {
                                    if v != 0.0 {
                                        *w = true;
                                        first = first.min(i);
                                        end = i + 1;
                                    }
                                }
                            }
                            Some(m) => {
                                for (i, ((w, &v), &req)) in
                                    wanted.iter_mut().zip(out.iter()).zip(m).enumerate()
                                {
                                    if req && v != 0.0 {
                                        *w = true;
                                        first = first.min(i);
                                        end = i + 1;
                                    }
                                }
                            }
                        }
                        if first < end {
                            let mut right = buffers.take();
                            let len = end - first;
                            self.eval_span(
                                *b,
                                start + first,
                                &mut right[..len],
                                Some(&wanted[first..end]),
                                buffers,
                            );
                            for ((a, &w), &r) in out[first..end]
                                .iter_mut()
                                .zip(&wanted[first..end])
                                .zip(&right[..len])
                            {
                                if w {
                                    *a *= r;
                                }
                            }
                            buffers.give(right);
                        }
                        match mask {
                            None => {
                                for a in out.iter_mut() {
                                    if *a == 0.0 {
                                        *a = 0.0;
                                    }
                                }
                            }
                            Some(m) => {
                                for (a, &req) in out.iter_mut().zip(m) {
                                    if req && *a == 0.0 {
                                        *a = 0.0;
                                    }
                                }
                            }
                        }
                    }
                    Binary::Min => {
                        let b_min = graph.bounds[*b as usize].0;
                        if !b_min.is_finite() {
                            let mut right = buffers.take();
                            self.eval_span(*b, start, &mut right[..out.len()], mask, buffers);
                            combine(out, &right[..], f32::min);
                            buffers.give(right);
                            return;
                        }
                        let mut wanted = [false; LEN];
                        let wanted = &mut wanted[..out.len()];
                        let mut first = usize::MAX;
                        let mut end = 0;
                        match mask {
                            None => {
                                for (i, (w, &v)) in wanted.iter_mut().zip(out.iter()).enumerate() {
                                    if v >= b_min || v.is_nan() {
                                        *w = true;
                                        first = first.min(i);
                                        end = i + 1;
                                    }
                                }
                            }
                            Some(m) => {
                                for (i, ((w, &v), &req)) in
                                    wanted.iter_mut().zip(out.iter()).zip(m).enumerate()
                                {
                                    if req && (v >= b_min || v.is_nan()) {
                                        *w = true;
                                        first = first.min(i);
                                        end = i + 1;
                                    }
                                }
                            }
                        }
                        if first < end {
                            self.apply_min_right(*a, *b, start, out, wanted, first, end, buffers);
                        }
                    }
                    Binary::Max => {
                        let b_max = graph.bounds[*b as usize].1;
                        if !b_max.is_finite() {
                            let mut right = buffers.take();
                            self.eval_span(*b, start, &mut right[..out.len()], mask, buffers);
                            combine(out, &right[..], f32::max);
                            buffers.give(right);
                            return;
                        }
                        let mut wanted = [false; LEN];
                        let wanted = &mut wanted[..out.len()];
                        let mut first = usize::MAX;
                        let mut end = 0;
                        match mask {
                            None => {
                                for (i, (w, &v)) in wanted.iter_mut().zip(out.iter()).enumerate() {
                                    if v <= b_max || v.is_nan() {
                                        *w = true;
                                        first = first.min(i);
                                        end = i + 1;
                                    }
                                }
                            }
                            Some(m) => {
                                for (i, ((w, &v), &req)) in
                                    wanted.iter_mut().zip(out.iter()).zip(m).enumerate()
                                {
                                    if req && (v <= b_max || v.is_nan()) {
                                        *w = true;
                                        first = first.min(i);
                                        end = i + 1;
                                    }
                                }
                            }
                        }
                        if first < end {
                            let mut right = buffers.take();
                            let len = end - first;
                            self.eval_span(
                                *b,
                                start + first,
                                &mut right[..len],
                                Some(&wanted[first..end]),
                                buffers,
                            );
                            for ((a, &w), &r) in out[first..end]
                                .iter_mut()
                                .zip(&wanted[first..end])
                                .zip(&right[..len])
                            {
                                if w {
                                    *a = a.max(r);
                                }
                            }
                            buffers.give(right);
                        }
                    }
                    Binary::Add | Binary::Sub | Binary::Div => {
                        let mut right = buffers.take();
                        self.eval_span(*b, start, &mut right[..out.len()], mask, buffers);
                        match op {
                            Binary::Add => combine(out, &right[..], |a, b| a + b),
                            Binary::Sub => combine(out, &right[..], |a, b| a - b),
                            Binary::Div => combine(out, &right[..], |a, b| a / b),
                            _ => unreachable!(),
                        }
                        buffers.give(right);
                    }
                }
            }
            Node::MulConst(a, c) => {
                self.eval_span(*a, start, out, mask, buffers);
                out.iter_mut().for_each(|v| *v *= c);
            }
            Node::Unary(op, a) => {
                if matches!(op, crate::density::Unary::Squeeze) && mask.is_none() {
                    let mut inner = *a;
                    while let Node::Cache(next) = graph.nodes[inner as usize] {
                        inner = next;
                    }
                    if matches!(graph.nodes[inner as usize], Node::Upscale { .. })
                        && self.lattices.fill_column_all_squeezed(
                            graph,
                            inner,
                            [self.x, self.z],
                            start,
                            out,
                        )
                    {
                        return;
                    }
                }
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
                let mask_slice = mask.unwrap_or(&[true; LEN][..out.len()]);
                self.eval_span(*alpha, start, out, mask, buffers);
                let len = out.len();
                if let Node::Constant(a) = graph.nodes[*first as usize] {
                    let a_short_circuits = a.is_finite() && a != 0.0;
                    let mut wanted_b = [false; LEN];
                    let wanted_b = &mut wanted_b[..len];
                    let mut b_first = usize::MAX;
                    let mut b_end = 0;
                    for (i, ((w, &t), &req)) in wanted_b
                        .iter_mut()
                        .zip(out.iter())
                        .zip(mask_slice)
                        .enumerate()
                    {
                        if req && !(t == 0.0 && a_short_circuits) {
                            *w = true;
                            b_first = b_first.min(i);
                            b_end = i + 1;
                        }
                    }
                    if b_first < b_end {
                        let mut b_buf = buffers.take();
                        let b_len = b_end - b_first;
                        self.eval_span(
                            *second,
                            start + b_first,
                            &mut b_buf[..b_len],
                            Some(&wanted_b[b_first..b_end]),
                            buffers,
                        );
                        for (t, &req) in out[..b_first].iter_mut().zip(&mask_slice[..b_first]) {
                            if req {
                                *t = a;
                            }
                        }
                        for ((t, &b), &req) in out[b_first..b_end]
                            .iter_mut()
                            .zip(&b_buf[..b_len])
                            .zip(&mask_slice[b_first..b_end])
                        {
                            if req {
                                *t = if *t == 1.0 {
                                    b
                                } else if *t == 0.0 && a_short_circuits {
                                    a
                                } else {
                                    a + *t * (b - a)
                                };
                            }
                        }
                        for (t, &req) in out[b_end..len].iter_mut().zip(&mask_slice[b_end..len]) {
                            if req {
                                *t = a;
                            }
                        }
                        buffers.give(b_buf);
                    } else {
                        for (t, &req) in out.iter_mut().zip(mask_slice) {
                            if req {
                                *t = a;
                            }
                        }
                    }
                    return;
                }
                let mut a_buf = buffers.take();
                let mut wanted_a = [false; LEN];
                let wanted_a = &mut wanted_a[..len];
                let mut a_first = usize::MAX;
                let mut a_end = 0;
                for (i, ((w, &t), &req)) in wanted_a
                    .iter_mut()
                    .zip(out.iter())
                    .zip(mask_slice)
                    .enumerate()
                {
                    if req && t != 1.0 {
                        *w = true;
                        a_first = a_first.min(i);
                        a_end = i + 1;
                    }
                }
                if a_first < a_end {
                    self.eval_span(
                        *first,
                        start + a_first,
                        &mut a_buf[a_first..a_end],
                        Some(&wanted_a[a_first..a_end]),
                        buffers,
                    );
                }
                let mut b_buf = buffers.take();
                let mut wanted_b = [false; LEN];
                let wanted_b = &mut wanted_b[..len];
                let mut b_first = usize::MAX;
                let mut b_end = 0;
                for (i, (((w, &t), &a), &req)) in wanted_b
                    .iter_mut()
                    .zip(out.iter())
                    .zip(a_buf[..len].iter())
                    .zip(mask_slice)
                    .enumerate()
                {
                    if req && !(t == 0.0 && a.is_finite() && a != 0.0) {
                        *w = true;
                        b_first = b_first.min(i);
                        b_end = i + 1;
                    }
                }
                if b_first < b_end {
                    self.eval_span(
                        *second,
                        start + b_first,
                        &mut b_buf[b_first..b_end],
                        Some(&wanted_b[b_first..b_end]),
                        buffers,
                    );
                }
                for (((t, &a), &b), &req) in out
                    .iter_mut()
                    .zip(a_buf[..len].iter())
                    .zip(b_buf[..len].iter())
                    .zip(mask_slice)
                {
                    if req {
                        *t = if *t == 1.0 {
                            b
                        } else if *t == 0.0 && a.is_finite() && a != 0.0 {
                            a
                        } else {
                            a + *t * (b - a)
                        };
                    }
                }
                buffers.give(a_buf);
                buffers.give(b_buf);
            }
            Node::RangeChoice {
                input,
                min,
                max,
                inside,
                outside,
            } => {
                // Fast path when `input` is a Y gradient (e.g. ore veins, noodle
                // caves): classify the contiguous range `[in_lo, in_hi)` in O(log n)
                // and evaluate sub-slices directly in place, preserving `mask = None`.
                if let Node::Gradient(g) = graph.nodes[*input as usize]
                    && g.axis == crate::density::Axis::Y
                {
                    self.choose_range_gradient(
                        start, out, mask, g, *min, *max, *inside, *outside, buffers,
                    );
                    return;
                }
                let mask_slice = mask.unwrap_or(&[true; LEN][..out.len()]);
                self.eval_span(*input, start, out, mask, buffers);
                self.choose_range(
                    start, out, mask_slice, *min, *max, *inside, *outside, buffers,
                );
            }
            Node::IntervalSelect {
                input,
                thresholds,
                functions,
            } => {
                let mask_slice = mask.unwrap_or(&[true; LEN][..out.len()]);
                self.eval_span(*input, start, out, mask, buffers);
                let pick = |v: f32| thresholds.iter().take_while(|&&t| v >= t).count();
                self.choose(start, out, mask_slice, functions, pick, buffers);
            }
            _ => match mask {
                None => {
                    for (i, v) in out.iter_mut().enumerate() {
                        *v = self.point(id, bottom + i as i32);
                    }
                }
                Some(m) => {
                    for (i, (v, &wanted)) in out.iter_mut().zip(m).enumerate() {
                        if wanted {
                            *v = self.point(id, bottom + i as i32);
                        }
                    }
                }
            },
        }
    }

    /// Specialisation of [`Self::choose_range`] when the selector is a
    /// monotonic Y gradient: finds the single contiguous index interval
    /// `[in_lo, in_hi)` where `min <= g.at(bottom + i) < max` in O(log n) and
    /// evaluates up to three disjoint slices directly into `out`.
    #[allow(clippy::too_many_arguments)]
    fn choose_range_gradient(
        &self,
        start: usize,
        out: &mut [f32],
        mask: Option<&[bool]>,
        g: crate::density::Gradient,
        min: f32,
        max: f32,
        inside: NodeId,
        outside: NodeId,
        buffers: &mut Buffers,
    ) {
        let len = out.len();
        if len == 0 {
            return;
        }
        let bottom = MIN_Y + start as i32;
        let (in_lo, in_hi) = gradient_in_range(g, bottom, len, min, max);
        let eval_slice =
            |branch: NodeId, a: usize, b: usize, out: &mut [f32], buffers: &mut Buffers| {
                if a >= b {
                    return;
                }
                match mask {
                    None => {
                        self.eval_span(branch, start + a, &mut out[a..b], None, buffers);
                    }
                    Some(m) => {
                        let slice = &m[a..b];
                        let Some(first) = slice.iter().position(|&w| w) else {
                            return;
                        };
                        let last = slice.iter().rposition(|&w| w).unwrap();
                        let sub_a = a + first;
                        let sub_b = a + last + 1;
                        self.eval_span(
                            branch,
                            start + sub_a,
                            &mut out[sub_a..sub_b],
                            Some(&m[sub_a..sub_b]),
                            buffers,
                        );
                    }
                }
            };
        eval_slice(outside, 0, in_lo, out, buffers);
        eval_slice(inside, in_lo, in_hi, out, buffers);
        eval_slice(outside, in_hi, len, out, buffers);
    }

    /// Two-way specialisation of [`Self::choose`] for `RangeChoice`: classifies
    /// the column in one pass, avoiding a second stack mask when `outside` is a
    /// constant or inactive.
    #[allow(clippy::too_many_arguments)]
    fn choose_range(
        &self,
        start: usize,
        out: &mut [f32],
        mask: &[bool],
        min: f32,
        max: f32,
        inside: NodeId,
        outside: NodeId,
        buffers: &mut Buffers,
    ) {
        let len = out.len();
        let mut in_mask = [false; LEN];
        let mut in_first = usize::MAX;
        let mut in_end = 0;
        let mut out_first = usize::MAX;
        let mut out_end = 0;
        for (i, (&v, &req)) in out.iter().zip(mask).enumerate() {
            if !req {
                continue;
            }
            if v >= min && v < max {
                in_mask[i] = true;
                in_first = in_first.min(i);
                in_end = i + 1;
            } else {
                out_first = out_first.min(i);
                out_end = i + 1;
            }
        }
        let has_in = in_first < in_end;
        let has_out = out_first < out_end;
        if !has_in && !has_out {
            return;
        }
        if has_in && !has_out {
            self.eval_span(
                inside,
                start + in_first,
                &mut out[in_first..in_end],
                Some(&in_mask[in_first..in_end]),
                buffers,
            );
            return;
        }
        if has_out && !has_in {
            self.eval_span(
                outside,
                start + out_first,
                &mut out[out_first..out_end],
                Some(&mask[out_first..out_end]),
                buffers,
            );
            return;
        }
        // Both branches are active. Handle constant branches in place without a
        // scratch buffer, and only build `out_mask` when `outside` needs eval.
        let mut values = None;
        if let Node::Constant(value) = self.graph.nodes[inside as usize] {
            for (v, &wanted) in out[in_first..in_end]
                .iter_mut()
                .zip(&in_mask[in_first..in_end])
            {
                if wanted {
                    *v = value;
                }
            }
        } else {
            let buf = values.get_or_insert_with(|| buffers.take());
            let slice = &mut buf[..in_end - in_first];
            self.eval_span(
                inside,
                start + in_first,
                slice,
                Some(&in_mask[in_first..in_end]),
                buffers,
            );
            for ((v, &wanted), &value) in out[in_first..in_end]
                .iter_mut()
                .zip(&in_mask[in_first..in_end])
                .zip(slice.iter())
            {
                if wanted {
                    *v = value;
                }
            }
        }
        if let Node::Constant(value) = self.graph.nodes[outside as usize] {
            for ((v, &req), &is_in) in out[out_first..out_end]
                .iter_mut()
                .zip(&mask[out_first..out_end])
                .zip(&in_mask[out_first..out_end])
            {
                if req && !is_in {
                    *v = value;
                }
            }
        } else {
            // Reuse `in_mask` in place as `out_mask` for `out_first..out_end`!
            for (slot, &req) in in_mask[out_first..out_end]
                .iter_mut()
                .zip(&mask[out_first..out_end])
            {
                *slot = req && !*slot;
            }
            let buf = values.get_or_insert_with(|| buffers.take());
            let slice = &mut buf[..out_end - out_first];
            self.eval_span(
                outside,
                start + out_first,
                slice,
                Some(&in_mask[out_first..out_end]),
                buffers,
            );
            for ((v, &wanted), &value) in out[out_first..out_end]
                .iter_mut()
                .zip(&in_mask[out_first..out_end])
                .zip(slice.iter())
            {
                if wanted {
                    *v = value;
                }
            }
        }
        let _ = len;
        if let Some(buf) = values {
            buffers.give(buf);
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
            self.eval_span(id, start + first, values, Some(chosen), buffers);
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

/// Returns the contiguous index slice `(in_lo, in_hi)` inside `0..len` where
/// `min <= g.at(bottom + i) < max`, using the monotonicity of a clamped linear
/// gradient in `O(log len)` evaluations (2 when entirely inside or outside).
fn gradient_in_range(
    g: crate::density::Gradient,
    bottom: i32,
    len: usize,
    min: f32,
    max: f32,
) -> (usize, usize) {
    if len == 0 || min.partial_cmp(&max) != Some(std::cmp::Ordering::Less) {
        return (0, 0);
    }
    let first = g.at(bottom);
    let last = g.at(bottom + (len - 1) as i32);
    let partition = |mut lo: usize, mut hi: usize, pred: &dyn Fn(usize) -> bool| {
        while lo < hi {
            let mid = lo + ((hi - lo) >> 1);
            if pred(mid) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    };
    if g.slope >= 0.0 {
        if last < min || first >= max {
            return (0, 0);
        }
        if first >= min && last < max {
            return (0, len);
        }
        let in_lo = if first >= min {
            0
        } else {
            partition(0, len, &|i| g.at(bottom + i as i32) < min)
        };
        let in_hi = if last < max {
            len
        } else {
            partition(in_lo, len, &|i| g.at(bottom + i as i32) < max)
        };
        (in_lo, in_hi)
    } else {
        if first < min || last >= max {
            return (0, 0);
        }
        if first < max && last >= min {
            return (0, len);
        }
        let in_lo = if first < max {
            0
        } else {
            partition(0, len, &|i| g.at(bottom + i as i32) >= max)
        };
        let in_hi = if last >= min {
            len
        } else {
            partition(in_lo, len, &|i| g.at(bottom + i as i32) >= min)
        };
        (in_lo, in_hi)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::density::{Axis, Gradient};

    #[test]
    fn gradient_in_range_matches_linear_scan() {
        let cases = [
            Gradient {
                axis: Axis::Y,
                from: -64,
                from_value: -64.0,
                slope: 1.0,
                low: -64.0,
                high: 320.0,
            },
            Gradient {
                axis: Axis::Y,
                from: 0,
                from_value: 1.0,
                slope: -0.025,
                low: -1.0,
                high: 1.0,
            },
            Gradient {
                axis: Axis::Y,
                from: 10,
                from_value: 0.5,
                slope: 0.0,
                low: 0.5,
                high: 0.5,
            },
            Gradient {
                axis: Axis::Y,
                from: -60,
                from_value: -1.5,
                slope: 0.017,
                low: -1.5,
                high: 1.5,
            },
        ];
        let bounds = [
            (-100.0, -50.0),
            (-60.0, 51.0),
            (0.0, 1.0),
            (-0.5, 0.5),
            (0.5, 0.5),
            (10.0, -10.0),
            (-1e6, 0.0),
        ];
        for g in cases {
            for &(min, max) in &bounds {
                for &(bottom, len) in &[(-64, 384), (-64, 1), (0, 128), (50, 200)] {
                    let (lo, hi) = gradient_in_range(g, bottom, len, min, max);
                    for i in 0..len {
                        let v = g.at(bottom + i as i32);
                        let expected = v >= min && v < max;
                        let got = i >= lo && i < hi;
                        assert_eq!(
                            got,
                            expected,
                            "g={g:?} [{min}, {max}) y={}",
                            bottom + i as i32
                        );
                    }
                }
            }
        }
    }
}
