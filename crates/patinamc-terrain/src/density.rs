//! Density functions: the data-driven expressions that shape terrain.
//!
//! A [`Graph`] holds every function the generator uses as a flat list of
//! nodes. A named function referenced from several places becomes one node,
//! so per-position caches can key on it. Values are single precision
//! throughout; each operation rounds where vanilla's does, which the parity
//! tests check against vanilla's own output.
//!
//! Vanilla samples functions two ways: one block at a time, and a whole
//! volume at once. They agree everywhere except inside `interpolated`, where
//! the volume path walks up each cell in steps rather than interpolating
//! afresh, so [`Mode`] says which one to reproduce.

use std::collections::HashMap;

use serde_json::Value;

use crate::{
    blended::{Blended, BlendedParams},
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
    /// A volume at once, within a chunk whose `interpolated` corners are
    /// already worked out.
    Chunk(&'a Lattices),
}

impl Mode<'_> {
    fn is_volume(self) -> bool {
        !matches!(self, Mode::Point)
    }
}

/// The corner values of a chunk's `interpolated` functions, so each corner
/// is worked out once rather than once per block, and the values all the
/// way down one column, so a pass that goes column by column interpolates
/// each block once.
pub struct Lattices {
    /// The chunk's lowest block x and z.
    origin: [i32; 2],
    /// The `interpolated` nodes covered, in slot order.
    nodes: Vec<NodeId>,
    /// Per graph node, its slot, or `NONE`.
    slots: Box<[u8]>,
    /// Per node, the corners in `(z * 5 + x) * 49 + y` order.
    values: Vec<f32>,
    /// Per root, the slots it reaches, as bits.
    reach: Vec<u64>,
    /// The column [`Self::focus`] last worked out, which slots it worked
    /// out, and per slot its values from the bottom of the world up.
    column: [i32; 2],
    ready: u64,
    column_values: Vec<f32>,
}

impl Lattices {
    const XZ: usize = 16 / 4 + 1;
    const Y: usize = 384 / 8 + 1;
    const SIZE: usize = Self::XZ * Self::XZ * Self::Y;
    const HEIGHT: usize = 384;
    const NONE: u8 = u8::MAX;

    /// Works out the corners of every 4 by 8 `interpolated` node `roots`
    /// reach, for the chunk at `chunk_x`, `chunk_z`.
    pub fn new(graph: &Graph, roots: &[NodeId], chunk_x: i32, chunk_z: i32) -> Self {
        // The lattice nodes under one root.
        let under = |root: NodeId| {
            let mut found = Vec::new();
            let mut seen = vec![false; graph.nodes.len()];
            let mut stack = vec![root];
            while let Some(id) = stack.pop() {
                if std::mem::replace(&mut seen[id as usize], true) {
                    continue;
                }
                let node = &graph.nodes[id as usize];
                if let Node::Interpolated {
                    cell_xz: 4,
                    cell_y: 8,
                    ..
                } = node
                {
                    found.push(id);
                }
                node.for_each_child(|c| stack.push(c));
            }
            found
        };
        let per_root: Vec<Vec<NodeId>> = roots.iter().map(|&r| under(r)).collect();
        let mut nodes: Vec<NodeId> = per_root.iter().flatten().copied().collect();
        nodes.sort_unstable();
        nodes.dedup();
        assert!(nodes.len() <= 64, "at most 64 interpolated nodes");
        let mut slots = vec![Self::NONE; graph.nodes.len()].into_boxed_slice();
        for (slot, &id) in nodes.iter().enumerate() {
            slots[id as usize] = slot as u8;
        }
        let reach = per_root
            .iter()
            .map(|found| {
                found
                    .iter()
                    .fold(0, |bits, &id| bits | 1 << slots[id as usize])
            })
            .collect();
        let origin = [chunk_x * 16, chunk_z * 16];
        let memo = Memo::new(graph);
        let mut values = Vec::with_capacity(nodes.len() * Self::SIZE);
        for &id in &nodes {
            let Node::Interpolated { input, .. } = graph.nodes[id as usize] else {
                unreachable!()
            };
            for z in 0..Self::XZ as i32 {
                for x in 0..Self::XZ as i32 {
                    for y in 0..Self::Y as i32 {
                        let p = [origin[0] + x * 4, -64 + y * 8, origin[1] + z * 4];
                        values.push(graph.sample_with(input, p, Mode::Volume, &memo));
                    }
                }
            }
        }
        let column_values = vec![0.0; nodes.len() * Self::HEIGHT];
        Self {
            origin,
            nodes,
            slots,
            values,
            reach,
            column: [i32::MIN; 2],
            ready: 0,
            column_values,
        }
    }

    /// The corner of node `id` at block `p`, which must be a corner in the
    /// chunk, if this covers it.
    #[inline]
    fn corner(&self, id: NodeId, p: [i32; 3]) -> Option<f32> {
        let slot = self.slots[id as usize];
        if slot == Self::NONE {
            return None;
        }
        let x = ((p[0] - self.origin[0]) / 4) as usize;
        let z = ((p[2] - self.origin[1]) / 4) as usize;
        let y = ((p[1] + 64) / 8) as usize;
        Some(self.values[usize::from(slot) * Self::SIZE + (z * Self::XZ + x) * Self::Y + y])
    }

    /// The slots the roots at `roots` (indices into the list [`Self::new`]
    /// had) reach, for [`Self::focus`].
    pub fn reach(&self, roots: std::ops::Range<usize>) -> u64 {
        self.reach
            .iter()
            .skip(roots.start)
            .take(roots.end.saturating_sub(roots.start))
            .fold(0, |a, b| a | b)
    }

    /// Interpolates the nodes in `slots` down the column at block `x`, `z`
    /// in the chunk, the way vanilla's volume path does, for the blocks
    /// there to read.
    pub fn focus(&mut self, x: i32, z: i32, slots: u64) {
        if self.column != [x, z] {
            self.column = [x, z];
            self.ready = 0;
        }
        let wanted = slots & !self.ready;
        if wanted == 0 {
            return;
        }
        self.ready |= wanted;
        let lerp = crate::noise::lerp;
        let (lx, lz) = (x - self.origin[0], z - self.origin[1]);
        let (cx, cz) = ((lx / 4) as usize, (lz / 4) as usize);
        let (tx, tz) = ((lx % 4) as f32 / 4.0, (lz % 4) as f32 / 4.0);
        for slot in (0..self.nodes.len()).filter(|s| wanted >> s & 1 != 0) {
            let corners = &self.values[slot * Self::SIZE..(slot + 1) * Self::SIZE];
            let at = |i: usize, k: usize, j: usize| {
                corners[((cz + k) * Self::XZ + cx + i) * Self::Y + j]
            };
            let layer = |j: usize| {
                let along_z = |i| lerp(tz, at(i, 0, j), at(i, 1, j));
                lerp(tx, along_z(0), along_z(1))
            };
            let out = &mut self.column_values[slot * Self::HEIGHT..(slot + 1) * Self::HEIGHT];
            let mut floor = layer(0);
            for (cell, blocks) in out.chunks_mut(8).enumerate() {
                let ceiling = layer(cell + 1);
                let step = (ceiling - floor) / 8.0;
                let mut v = floor;
                blocks[0] = v;
                for b in &mut blocks[1..] {
                    v += step;
                    *b = v;
                }
                floor = ceiling;
            }
        }
    }

    /// Copies node `id`'s values down the focused column into `out`, if they
    /// were worked out.
    pub(crate) fn copy_column(&self, id: NodeId, out: &mut [f32; Self::HEIGHT]) -> bool {
        let slot = self.slots[id as usize];
        if slot == Self::NONE || self.ready >> slot & 1 == 0 {
            return false;
        }
        let start = usize::from(slot) * Self::HEIGHT;
        out.copy_from_slice(&self.column_values[start..start + Self::HEIGHT]);
        true
    }

    /// Node `id`'s value at block `p`, if `p` is in the focused column and
    /// the node's values there were worked out.
    #[inline]
    fn in_column(&self, id: NodeId, p: [i32; 3]) -> Option<f32> {
        let slot = self.slots[id as usize];
        if slot == Self::NONE || self.column != [p[0], p[2]] || self.ready >> slot & 1 == 0 {
            return None;
        }
        Some(self.column_values[usize::from(slot) * Self::HEIGHT + (p[1] + 64) as usize])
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

/// A block and a value there.
type PointValue = ([i32; 3], f32);

impl Memo {
    const NONE: u32 = u32::MAX;
    const PER_NODE: usize = 16;
    const EMPTY: (i32, i32, f32) = (i32::MIN, i32::MIN, 0.0);
    const NO_POINT: PointValue = ([i32::MIN; 3], 0.0);

    pub fn new(graph: &Graph) -> Self {
        let mut count = 0;
        let first = graph
            .nodes
            .iter()
            .zip(&graph.axes)
            .map(|(node, axes)| {
                let cheap = matches!(node, Node::Constant(_) | Node::Gradient(_));
                if axes & AXIS_Y != 0 || cheap {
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
        let column =
            (((x >> 2) & 3) | (((z >> 2) & 3) << 2)) ^ (((x >> 4) & 1) * 5) ^ (((z >> 4) & 1) * 10);
        Some(&self.slots[first as usize + column as usize])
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
#[inline(always)]
pub fn lerp_exact(t: f32, a: impl FnOnce() -> f32, b: impl FnOnce() -> f32) -> f32 {
    if t == 1.0 {
        return b();
    }
    let a = a();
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
    Interpolated {
        input: NodeId,
        cell_xz: i32,
        cell_y: i32,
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
            | Node::Interpolated { input: a, .. } => f(*a),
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
    pub blended: Vec<Blended>,
    /// Which axes each node's value depends on, as bits: x 1, y 2, z 4.
    pub axes: Vec<u8>,
}

pub const AXIS_X: u8 = 1;
pub const AXIS_Y: u8 = 2;
pub const AXIS_Z: u8 = 4;

/// Turns density function JSON into a [`Graph`].
pub struct Builder<'a> {
    functions: &'a serde_json::Map<String, Value>,
    noise_params: &'a serde_json::Map<String, Value>,
    graph: Graph,
    named: HashMap<String, NodeId>,
    noise_ids: HashMap<String, u32>,
}

impl<'a> Builder<'a> {
    pub fn new(
        functions: &'a serde_json::Map<String, Value>,
        noise_params: &'a serde_json::Map<String, Value>,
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
            },
            named: HashMap::new(),
            noise_ids: HashMap::new(),
        }
    }

    pub fn finish(self) -> Graph {
        self.graph
    }

    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    fn push(&mut self, node: Node) -> NodeId {
        let axes = self.graph.node_axes(&node);
        self.graph.nodes.push(node);
        self.graph.axes.push(axes);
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
                let blended = Blended::new(&mut self.random.from_name("minecraft:terrain"), params);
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
            "interpolated" => Node::Interpolated {
                input: self.build(field("input")?)?,
                cell_xz: int("cell_size_xz")?,
                cell_y: int("cell_size_y")?,
            },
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
            Node::Interpolated { input, .. } => of(input),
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

    /// The value of `id` at a block, as vanilla's `mode` path would give it.
    pub fn sample(&self, id: NodeId, p: [i32; 3], mode: Mode) -> f32 {
        self.eval(id, p, mode, None)
    }

    /// As [`Self::sample`], remembering column-only values in `memo`, which
    /// must only ever be used with the one `mode`.
    pub fn sample_with(&self, id: NodeId, p: [i32; 3], mode: Mode, memo: &Memo) -> f32 {
        self.eval(id, p, mode, Some(memo))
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
                if matches!(op, Binary::Mul) && a == 0.0 {
                    return 0.0;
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
            Node::Interpolated {
                input,
                cell_xz,
                cell_y,
            } => self.interpolate(id, *input, p, [*cell_xz, *cell_y], mode, memo),
            Node::Cache(a) => match memo.and_then(|m| m.point(id)) {
                Some(cell) if cell.get().0 == p => cell.get().1,
                Some(cell) => {
                    let v = self.eval(*a, p, mode, memo);
                    cell.set((p, v));
                    v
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

    /// Trilinear interpolation of `input` between the corners of the cell
    /// holding `p`. A single block lerps along x, then y, then z. The volume
    /// path lerps along z, then x, and then steps up the cell one block at a
    /// time from its floor, adding an eighth (or whatever the cell height
    /// gives) of the rise each step.
    fn interpolate(
        &self,
        id: NodeId,
        input: NodeId,
        p: [i32; 3],
        [cell_xz, cell_y]: [i32; 2],
        mode: Mode,
        memo: Option<&Memo>,
    ) -> f32 {
        if let Mode::Chunk(lattices) = mode
            && let Some(v) = lattices.in_column(id, p)
        {
            return v;
        }
        let [x, y, z] = p;
        let (x0, y0, z0) = (
            x.div_euclid(cell_xz) * cell_xz,
            y.div_euclid(cell_y) * cell_y,
            z.div_euclid(cell_xz) * cell_xz,
        );
        let corner = |i: i32, j: i32, k: i32| {
            let c = [x0 + i * cell_xz, y0 + j * cell_y, z0 + k * cell_xz];
            match mode {
                Mode::Chunk(lattices) => lattices.corner(id, c),
                _ => None,
            }
            .unwrap_or_else(|| self.eval(input, c, mode, memo))
        };
        let lerp = crate::noise::lerp;
        let tx = (x - x0) as f32 / cell_xz as f32;
        let ty = (y - y0) as f32 / cell_y as f32;
        let tz = (z - z0) as f32 / cell_xz as f32;
        match mode {
            Mode::Point => {
                let along_x = |j, k| lerp(tx, corner(0, j, k), corner(1, j, k));
                let along_y = |k| lerp(ty, along_x(0, k), along_x(1, k));
                lerp(tz, along_y(0), along_y(1))
            }
            Mode::Volume | Mode::Chunk(_) => {
                let layer = |j| {
                    let along_z = |i| lerp(tz, corner(i, j, 0), corner(i, j, 1));
                    lerp(tx, along_z(0), along_z(1))
                };
                let floor = layer(0);
                if y == y0 {
                    return floor;
                }
                let step = (layer(1) - floor) / cell_y as f32;
                let mut v = floor;
                for _ in 0..y - y0 {
                    v += step;
                }
                v
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::random::Xoroshiro;
    use crate::test_util::reference;

    pub fn blob() -> Value {
        serde_json::from_str(crate::data::WORLDGEN_JSON).unwrap()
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
            );
            let id = builder.named(w[2]).unwrap();
            let graph = builder.finish();
            let bytes = std::fs::read(dir.join(file)).unwrap();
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
                        let ours = graph.sample(id, p, Mode::Volume).to_bits();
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
}

#[cfg(test)]
mod debug {
    use super::*;
    use crate::random::Xoroshiro;

    /// For working things out against the harness probe: reads lines of
    /// `seed json x y z` from the file `PATINAMC_PROBE` and prints our point
    /// value of each as float bits.
    #[test]
    #[ignore]
    fn probe_points() {
        let Some(path) = std::env::var_os("PATINAMC_PROBE") else {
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
            );
            let id = builder
                .build(&serde_json::from_str(&json).unwrap())
                .unwrap();
            let p: Vec<i32> = coords
                .split_whitespace()
                .map(|v| v.parse().unwrap())
                .collect();
            let mode = if std::env::var_os("PATINAMC_PROBE_VOLUME").is_some() {
                Mode::Volume
            } else {
                Mode::Point
            };
            let v = builder.graph().sample(id, [p[0], p[1], p[2]], mode);
            println!("{:x}", v.to_bits());
        }
    }
}
