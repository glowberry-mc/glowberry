//! Trees: a trunk, foliage and decorators, placed only where they fit.
//!
//! What `tools/feature-probe place` traces showed, for every tree:
//!
//! - The trunk height is drawn first, then the foliage placer's height and
//!   radius, before anything is read.
//! - The tree only grows if a column of layers around the trunk is free:
//!   air, a block trees replace, or a log. Some trees settle for a shorter
//!   trunk instead.
//! - Logs and leaves only replace air and the blocks trees replace. Leaves
//!   in water are waterlogged.
//! - Leaves take their nearest distance from the logs and the soil below.
//!   Existing leaves inside the new tree's box can also get nearer.

mod decorators;
mod roots;
mod shapes;

use std::sync::OnceLock;

use decorators::ExtraDecorator;
use roots::MangroveRoots;
use shapes::{ExtraFoliage, ExtraTrunk};

use glowberry_data::BlockState;
use glowberry_nbt::{Compound, Tag};
use serde_json::Value;

use crate::{
    block::{Blocks, Direction, is_water},
    decoration::{FeatureWorld, Heightmap},
    feature::Registries,
    provider::StateProvider,
    random::FeatureRandom,
    value::IntProvider,
};

#[derive(Debug)]
pub struct Tree {
    trunk_state: StateProvider,
    foliage_state: StateProvider,
    soil: StateProvider,
    trunk: Trunk,
    foliage: Foliage,
    size: Size,
    decorators: Box<[Decorator]>,
    ignore_vines: bool,
    roots: Option<Box<MangroveRoots>>,
}

impl Tree {
    pub fn parse(json: &Value, registries: &Registries<'_>) -> Self {
        Self {
            trunk_state: registries.provider(&json["trunk_provider"]),
            foliage_state: registries.provider(&json["foliage_provider"]),
            soil: registries.provider(&json["below_trunk_provider"]),
            trunk: Trunk::parse(&json["trunk_placer"]),
            foliage: Foliage::parse(&json["foliage_placer"]),
            size: Size::parse(&json["minimum_size"]),
            ignore_vines: json["ignore_vines"].as_bool().unwrap_or(false),
            roots: json.get("root_placer").and_then(|root| {
                (root["type"] == "minecraft:mangrove_root_placer")
                    .then(|| Box::new(MangroveRoots::parse(root, registries)))
            }),
            decorators: json["decorators"]
                .as_array()
                .map(|list| {
                    list.iter()
                        .map(|d| Decorator::parse(d, registries))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        origin: [i32; 3],
    ) -> bool {
        if matches!(self.trunk, Trunk::Unsupported) || matches!(self.foliage, Foliage::Unsupported)
        {
            return false;
        }
        let mut height = self.trunk.height(random);
        let foliage_height = self.foliage.height(random, height);
        let radius = self.foliage.radius(random, height, foliage_height);
        let mut trunk_origin = origin;
        if let Some(roots) = &self.roots {
            trunk_origin[1] += roots.offset.sample(random);
        }
        if origin[1] < -63 || trunk_origin[1] + height + 1 > 320 {
            return false;
        }
        let free = self.free_height(level, trunk_origin, height);
        if free < height {
            match self.size.min_clipped() {
                Some(min) if free >= min => height = free,
                _ => return false,
            }
        }
        let mut growth = Growth::new(level, origin);
        growth.track_leaves = matches!(
            self.foliage,
            Foliage::Extra {
                shape: ExtraFoliage::Cherry { .. },
                ..
            }
        ) || self
            .decorators
            .iter()
            .any(|decorator| matches!(decorator, Decorator::Extra(extra) if extra.uses_canopy()));
        if let Some(roots) = &self.roots
            && !roots.place(&mut growth, random, origin, trunk_origin)
        {
            return false;
        }
        let attachments = self
            .trunk
            .place(&mut growth, random, trunk_origin, height, self);
        for attachment in &attachments {
            self.foliage.place(
                &mut growth,
                random,
                self,
                attachment,
                foliage_height,
                radius,
            );
        }
        for decorator in &self.decorators {
            decorator.place(&mut growth, random, origin);
        }
        growth.set_distances();
        true
    }

    /// How many layers above `origin` are free for a trunk of `height`,
    /// or `height` if they all are.
    fn free_height(&self, level: &impl FeatureWorld, [x, y, z]: [i32; 3], height: i32) -> i32 {
        for dy in 0..=height + 1 {
            let r = self.size.radius(height, dy);
            for dx in -r..=r {
                for dz in -r..=r {
                    let state = level.block(x + dx, y + dy, z + dz);
                    if !(self.trunk.can_grow_through(state) || is_log(state))
                        || (!self.ignore_vines
                            && state.block() == glowberry_data::block::VINE.block())
                    {
                        return dy - 2;
                    }
                }
            }
        }
        height
    }
}

/// Blocks a growing tree may overwrite.
fn replaceable(state: BlockState) -> bool {
    static TAG: OnceLock<Blocks> = OnceLock::new();
    state.data().is_air()
        || TAG
            .get_or_init(|| Blocks::tag("minecraft:replaceable_by_trees"))
            .contains(state)
}

fn is_log(state: BlockState) -> bool {
    static TAG: OnceLock<Blocks> = OnceLock::new();
    TAG.get_or_init(|| Blocks::tag("minecraft:logs"))
        .contains(state)
}

/// A tree being placed: the level, and what the distance pass needs.
struct Growth<'a, L> {
    level: &'a mut L,
    /// Logs and the soil beneath them, where leaf distances count from.
    sources: JavaSet,
    /// The blocks actually placed for the trunk, including its soil.
    logs: JavaSet,
    /// The footprint of the lowest layer of placed trunk or soil blocks.
    trunk_base: Option<TrunkBase>,
    /// Where this tree put leaves, so each is listed once below.
    leaves: JavaSet,
    /// Non-leaf cells placed by this tree, carried into the edge shape update.
    shaped: Vec<[i32; 3]>,
    track_leaves: bool,
    lowest_leaf: Option<i32>,
    /// Whether these are a fallen tree's logs, which shelf mushrooms treat
    /// differently from a standing trunk.
    fallen: bool,
    /// The box around everything placed, which the distance pass stays in.
    low: [i32; 3],
    high: [i32; 3],
}

struct TrunkBase {
    y: i32,
    x: [i32; 2],
    z: [i32; 2],
}

impl<'a, L: FeatureWorld> Growth<'a, L> {
    fn new(level: &'a mut L, origin: [i32; 3]) -> Self {
        Self {
            level,
            sources: JavaSet::default(),
            logs: JavaSet::default(),
            trunk_base: None,
            leaves: Default::default(),
            shaped: Vec::new(),
            track_leaves: false,
            lowest_leaf: None,
            fallen: false,
            low: origin,
            high: origin,
        }
    }

    fn extend(&mut self, pos: [i32; 3]) {
        for i in 0..3 {
            self.low[i] = self.low[i].min(pos[i]);
            self.high[i] = self.high[i].max(pos[i]);
        }
    }

    fn set(&mut self, [x, y, z]: [i32; 3], state: BlockState) {
        self.level.set_block(x, y, z, state);
        self.extend([x, y, z]);
        self.shaped.push([x, y, z]);
    }

    fn get(&self, [x, y, z]: [i32; 3]) -> BlockState {
        self.level.block(x, y, z)
    }

    /// The soil under a trunk, from the tree's provider.
    fn soil(&mut self, random: &mut FeatureRandom, tree: &Tree, pos: [i32; 3]) {
        if let Some(state) = tree.soil.pick(self.level, random, pos) {
            self.set(pos, state);
            self.record_trunk(pos);
            self.sources.insert(pos);
        }
    }

    /// A log, if the tree may grow there, turned along `axis` if given.
    fn log(
        &mut self,
        random: &mut FeatureRandom,
        tree: &Tree,
        pos: [i32; 3],
        axis: Option<&str>,
    ) -> bool {
        if !tree.trunk.can_grow_through(self.get(pos)) {
            return false;
        }
        let Some(mut state) = tree.trunk_state.pick(self.level, random, pos) else {
            return false;
        };
        if let Some(axis) = axis {
            state = state.with_str("axis", axis).unwrap_or(state);
        }
        self.set(pos, state);
        self.sources.insert(pos);
        self.record_trunk(pos);
        true
    }

    /// A log placed by a foliage placer (such as a poplar cross-branch): it
    /// writes the log block without joining the trunk set read by decorators.
    fn foliage_log(
        &mut self,
        random: &mut FeatureRandom,
        tree: &Tree,
        pos: [i32; 3],
        axis: Option<&str>,
    ) -> bool {
        if !tree.trunk.can_grow_through(self.get(pos)) {
            return false;
        }
        let Some(mut state) = tree.trunk_state.pick(self.level, random, pos) else {
            return false;
        };
        if let Some(axis) = axis {
            state = state.with_str("axis", axis).unwrap_or(state);
        }
        self.set(pos, state);
        true
    }

    fn record_trunk(&mut self, pos: [i32; 3]) {
        self.logs.insert(pos);
        let [x, y, z] = pos;
        match &mut self.trunk_base {
            Some(base) if y > base.y => {}
            Some(base) if y == base.y => {
                base.x = [base.x[0].min(x), base.x[1].max(x)];
                base.z = [base.z[0].min(z), base.z[1].max(z)];
            }
            base => {
                *base = Some(TrunkBase {
                    y,
                    x: [x; 2],
                    z: [z; 2],
                })
            }
        }
    }

    /// A leaf, if the tree may grow there.
    fn leaf(&mut self, random: &mut FeatureRandom, tree: &Tree, pos: [i32; 3]) -> bool {
        use glowberry_data::property;
        let here = self.get(pos);
        if here.get(property::PERSISTENT) == Some(true) || !replaceable(here) {
            return false;
        }
        let Some(mut state) = tree.foliage_state.pick(self.level, random, pos) else {
            return false;
        };
        if is_water(here) {
            state = state.with(property::WATERLOGGED, true).unwrap_or(state);
        }
        self.level.set_block(pos[0], pos[1], pos[2], state);
        self.extend(pos);
        self.lowest_leaf = Some(self.lowest_leaf.map_or(pos[1], |y| y.min(pos[1])));
        if self.track_leaves {
            self.leaves.insert(pos);
        } else {
            self.shaped.push(pos);
        }
        true
    }

    /// Spread outwards from this tree's logs and soil. An equally near leaf
    /// still leads to its neighbours when two canopies overlap.
    fn set_distances(&mut self) {
        let (low, high) = (self.low, self.high);
        let inside = |p: [i32; 3]| (0..3).all(|i| (low[i]..=high[i]).contains(&p[i]));
        let mut shape = TreeFootprint::new(low, high);
        // Even a detached leaf refreshes the plants beside it.
        for pos in self.shaped.iter().copied().chain(self.leaves.iter()) {
            shape.fill(pos);
        }
        let mut layer = std::mem::take(&mut self.sources);
        let mut next = JavaSet::default();
        for pos in layer.iter() {
            shape.fill(pos);
        }
        for distance in 1u8..=6 {
            while layer.len != 0 {
                let pos = layer.pop_first();
                for [dx, dy, dz] in NEIGHBOURS {
                    let near = [pos[0] + dx, pos[1] + dy, pos[2] + dz];
                    if !inside(near) {
                        continue;
                    }
                    let state = self.get(near);
                    if state.data().is_air() {
                        continue;
                    }
                    let Some(known) = state.get(glowberry_data::property::DISTANCE) else {
                        continue;
                    };
                    if state.get(glowberry_data::property::PERSISTENT).is_none() {
                        continue;
                    }
                    if known >= distance {
                        if known != distance {
                            let leaf = state
                                .with(glowberry_data::property::DISTANCE, distance)
                                .unwrap();
                            self.level.set_block(near[0], near[1], near[2], leaf);
                        }
                        shape.fill(near);
                        next.insert(near);
                    }
                }
            }
            std::mem::swap(&mut layer, &mut next);
        }
        self.update_edges(&shape);
    }

    /// Runs shape updates across the boundary of the placed tree in vanilla's
    /// Z, Y, X axis order so adjacent plants and snowy soil stay consistent.
    fn update_edges(&mut self, shape: &TreeFootprint) {
        let [lx, ly, lz] = shape.low;
        let [sx, sy, sz] = shape.size;
        let visit = |this: &mut Self, a: [i32; 3], b: [i32; 3], dir: Direction| {
            this.refresh_edge(a, dir);
            this.refresh_edge(b, dir.opposite());
        };
        for dx in 0..sx {
            for dy in 0..sy {
                for dz in 0..sz {
                    if !shape.get(dx, dy, dz) {
                        continue;
                    }
                    let pos = [lx + dx, ly + dy, lz + dz];
                    if dz == 0 || !shape.get(dx, dy, dz - 1) {
                        visit(self, pos, [pos[0], pos[1], pos[2] - 1], Direction::North);
                    }
                    if dz + 1 == sz || !shape.get(dx, dy, dz + 1) {
                        visit(self, pos, [pos[0], pos[1], pos[2] + 1], Direction::South);
                    }
                }
            }
        }
        for dz in 0..sz {
            for dx in 0..sx {
                for dy in 0..sy {
                    if !shape.get(dx, dy, dz) {
                        continue;
                    }
                    let pos = [lx + dx, ly + dy, lz + dz];
                    if dy == 0 || !shape.get(dx, dy - 1, dz) {
                        visit(self, pos, [pos[0], pos[1] - 1, pos[2]], Direction::Down);
                    }
                    if dy + 1 == sy || !shape.get(dx, dy + 1, dz) {
                        visit(self, pos, [pos[0], pos[1] + 1, pos[2]], Direction::Up);
                    }
                }
            }
        }
        for dy in 0..sy {
            for dz in 0..sz {
                for dx in 0..sx {
                    if !shape.get(dx, dy, dz) {
                        continue;
                    }
                    let pos = [lx + dx, ly + dy, lz + dz];
                    if dx == 0 || !shape.get(dx - 1, dy, dz) {
                        visit(self, pos, [pos[0] - 1, pos[1], pos[2]], Direction::West);
                    }
                    if dx + 1 == sx || !shape.get(dx + 1, dy, dz) {
                        visit(self, pos, [pos[0] + 1, pos[1], pos[2]], Direction::East);
                    }
                }
            }
        }
    }

    fn refresh_edge(&mut self, pos: [i32; 3], from: Direction) {
        use glowberry_data::block::{
            AIR, BROWN_MUSHROOM, COCOA, FERN, LAVA, MANGROVE_LEAVES, MANGROVE_PROPAGULE,
            MELON_STEM, PALE_HANGING_MOSS, PUMPKIN_STEM, RED_MUSHROOM, SHORT_GRASS,
            SWEET_BERRY_BUSH, VINE, WATER,
        };
        use glowberry_data::property::{self, TallHalf};
        let state = self.get(pos);
        if state.data().is_air() {
            return;
        }
        let block = state.block();
        let [x, y, z] = pos;
        let [dx, dy, dz] = from.offset();
        let neighbour = || self.get([x + dx, y + dy, z + dz]);
        let updated = if let Some(distance) = state.get(property::DISTANCE)
            && state.get(property::PERSISTENT).is_some()
        {
            if !is_log(neighbour()) || distance != 1 {
                self.level.schedule_block_tick(x, y, z, block);
            }
            if state.get(property::WATERLOGGED) == Some(true) {
                self.level
                    .schedule_fluid_tick(x, y, z, state.data().fluid.kind());
            }
            state
        } else if block == WATER.block() || block == LAVA.block() {
            let fluid = state.data().fluid;
            if fluid.is_source() || neighbour().data().fluid.is_source() {
                self.level.schedule_fluid_tick(x, y, z, fluid.kind());
            }
            state
        } else if let Some(fence) = crate::block::fence_side(state, from, neighbour) {
            fence
        } else if block == VINE.block() {
            update_vine(self.level, pos, state, from)
        } else if [SHORT_GRASS, FERN, RED_MUSHROOM, BROWN_MUSHROOM]
            .iter()
            .any(|plant| block == plant.block())
        {
            if crate::predicate::survives(state, self.level, pos) {
                state
            } else {
                AIR
            }
        } else if block == MANGROVE_PROPAGULE.block() {
            if state.get(property::HANGING) == Some(true) {
                if from == Direction::Up
                    && self.get([pos[0], pos[1] + 1, pos[2]]).block() != MANGROVE_LEAVES.block()
                {
                    AIR
                } else {
                    state
                }
            } else if from == Direction::Down && !crate::predicate::survives(state, self.level, pos)
            {
                AIR
            } else {
                state
            }
        } else if block == PALE_HANGING_MOSS.block() {
            if from == Direction::Up {
                let above = self.get([pos[0], pos[1] + 1, pos[2]]);
                let ok = above.block() == PALE_HANGING_MOSS.block()
                    || air_or_leaves(above) && !above.data().is_air()
                    || crate::block::supports_on(above, Direction::Down);
                if ok { state } else { AIR }
            } else if from == Direction::Down {
                let below = self.get([pos[0], pos[1] - 1, pos[2]]);
                let tip = below.block() != PALE_HANGING_MOSS.block();
                state.with(property::TIP, tip).unwrap_or(state)
            } else {
                state
            }
        } else if block == COCOA.block() {
            static JUNGLE_LOGS: OnceLock<Blocks> = OnceLock::new();
            let facing = match state.get(property::FACING) {
                Some(property::Direction::South) => Direction::South,
                Some(property::Direction::West) => Direction::West,
                Some(property::Direction::East) => Direction::East,
                _ => Direction::North,
            };
            if from == facing {
                let [dx, dy, dz] = facing.offset();
                let support = self.get([pos[0] + dx, pos[1] + dy, pos[2] + dz]);
                if JUNGLE_LOGS
                    .get_or_init(|| Blocks::tag("minecraft:jungle_logs"))
                    .contains(support)
                {
                    state
                } else {
                    AIR
                }
            } else {
                state
            }
        } else if is_crop(state) && state.get(property::DOUBLE_BLOCK_HALF).is_none() {
            static SOIL: OnceLock<Blocks> = OnceLock::new();
            let supported = SOIL
                .get_or_init(|| Blocks::tag("minecraft:supports_crops"))
                .contains(self.get([x, y - 1, z]));
            let keeps_in_dark = block == MELON_STEM.block() || block == PUMPKIN_STEM.block();
            if supported && (keeps_in_dark || self.level.light_level(pos) >= 8) {
                state
            } else {
                AIR
            }
        } else if [SHORT_GRASS.block(), FERN.block(), SWEET_BERRY_BUSH.block()].contains(&block) {
            if crate::predicate::survives(state, self.level, pos) {
                state
            } else {
                AIR
            }
        } else if let Some(half) = state.get(property::DOUBLE_BLOCK_HALF) {
            match (half, from) {
                (TallHalf::Lower, Direction::Up) => {
                    let above = self.get([pos[0], pos[1] + 1, pos[2]]);
                    if above.block() == block
                        && above.get(property::DOUBLE_BLOCK_HALF) == Some(TallHalf::Upper)
                    {
                        state
                    } else {
                        AIR
                    }
                }
                (TallHalf::Upper, Direction::Down) => {
                    let below = self.get([pos[0], pos[1] - 1, pos[2]]);
                    if below.block() == block
                        && below.get(property::DOUBLE_BLOCK_HALF) == Some(TallHalf::Lower)
                    {
                        state
                    } else {
                        AIR
                    }
                }
                (TallHalf::Lower, Direction::Down)
                    if !crate::predicate::survives(state, self.level, pos) =>
                {
                    AIR
                }
                _ => state,
            }
        } else if from == Direction::Up && state.get(property::SNOWY).is_some() {
            static SNOW: OnceLock<Blocks> = OnceLock::new();
            let above = self.get([pos[0], pos[1] + 1, pos[2]]);
            let snowy = SNOW
                .get_or_init(|| Blocks::tag("minecraft:snow"))
                .contains(above);
            state.with(property::SNOWY, snowy).unwrap_or(state)
        } else {
            return;
        };
        if updated != state {
            self.level.set_block(pos[0], pos[1], pos[2], updated);
        }
    }
}

fn is_crop(state: BlockState) -> bool {
    static CROPS: OnceLock<Blocks> = OnceLock::new();
    CROPS
        .get_or_init(|| Blocks::tag("minecraft:crops"))
        .contains(state)
}

fn vine_supports(state: BlockState, face: Direction) -> bool {
    crate::block::supports_on(state, face)
        || crate::block::covers_face(state.data().collision.boxes(), face)
}

fn update_vine(
    level: &impl FeatureWorld,
    [x, y, z]: [i32; 3],
    state: BlockState,
    from: Direction,
) -> BlockState {
    use glowberry_data::property;
    if from == Direction::Down {
        return state;
    }
    let above = level.block(x, y + 1, z);
    let above_vine = above.block() == glowberry_data::block::VINE.block();
    let mut updated = state;
    let mut any = false;
    for (side, prop) in [
        (Direction::North, property::FENCE_NORTH),
        (Direction::East, property::FENCE_EAST),
        (Direction::South, property::FENCE_SOUTH),
        (Direction::West, property::FENCE_WEST),
    ] {
        if state.get(prop) != Some(true) {
            continue;
        }
        let [dx, dy, dz] = side.offset();
        let neighbour = level.block(x + dx, y + dy, z + dz);
        let supported = vine_supports(neighbour, side.opposite())
            || (above_vine && above.get(prop) == Some(true));
        if supported {
            any = true;
        } else {
            updated = updated.with(prop, false).unwrap();
        }
    }
    let had_up = state.get(property::UP) == Some(true);
    let up = had_up && vine_supports(above, Direction::Down);
    if had_up && !up {
        updated = updated.with(property::UP, false).unwrap();
    }
    if !any && !up {
        return glowberry_data::block::AIR;
    }
    updated
}

/// The blocks a tree wrote and the leaves it reached, as bits over its bounding box.
struct TreeFootprint {
    low: [i32; 3],
    size: [i32; 3],
    bits: Vec<u64>,
}

impl TreeFootprint {
    fn new(low: [i32; 3], high: [i32; 3]) -> Self {
        let size = [0, 1, 2].map(|i| (high[i] - low[i] + 1).max(0));
        let count = size[0] as usize * size[1] as usize * size[2] as usize;
        Self {
            low,
            size,
            bits: vec![0; count.div_ceil(64)],
        }
    }

    fn index(&self, dx: i32, dy: i32, dz: i32) -> usize {
        ((dx as usize * self.size[1] as usize) + dy as usize) * self.size[2] as usize + dz as usize
    }

    fn fill(&mut self, pos: [i32; 3]) {
        let d = [0, 1, 2].map(|i| pos[i] - self.low[i]);
        if (0..3).all(|i| (0..self.size[i]).contains(&d[i])) {
            let idx = self.index(d[0], d[1], d[2]);
            self.bits[idx / 64] |= 1 << (idx % 64);
        }
    }

    fn get(&self, dx: i32, dy: i32, dz: i32) -> bool {
        let idx = self.index(dx, dy, dz);
        (self.bits[idx / 64] >> (idx % 64)) & 1 != 0
    }
}

/// Down, up, north, south, west, east: the order vanilla visits them in.
const NEIGHBOURS: [[i32; 3]; 6] = [
    [0, -1, 0],
    [0, 1, 0],
    [0, 0, -1],
    [0, 0, 1],
    [-1, 0, 0],
    [1, 0, 0],
];

/// A set of positions that iterates in the order a Java `HashSet` of
/// block positions would: by bucket of vanilla's position hash, then by
/// insertion. The table doubles past three quarters full, or when an
/// overcrowded bucket would turn into a tree before the table is large enough.
struct JavaSet {
    /// Per bucket: `(head, tail, len)` indexing into `entries`, with `u32::MAX`
    /// marking an empty bucket.
    buckets: Vec<(u32, u32, u32)>,
    /// Stored positions and the next entry index in their bucket (`u32::MAX` at end).
    entries: Vec<([i32; 3], u32)>,
    len: usize,
    /// Head of the chain of popped entry slots awaiting reuse, linked
    /// through their next index.
    free: u32,
    /// Lowest bucket index that may still hold an entry.
    first_bucket: usize,
}

impl Default for JavaSet {
    fn default() -> Self {
        Self {
            buckets: Vec::new(),
            entries: Vec::new(),
            len: 0,
            free: Self::EMPTY,
            first_bucket: 0,
        }
    }
}

impl JavaSet {
    const EMPTY: u32 = u32::MAX;

    fn bucket(&self, [x, y, z]: [i32; 3]) -> usize {
        let hash = (y.wrapping_add(z.wrapping_mul(31)))
            .wrapping_mul(31)
            .wrapping_add(x) as u32;
        ((hash ^ (hash >> 16)) as usize) & (self.buckets.len() - 1)
    }

    fn contains(&self, pos: [i32; 3]) -> bool {
        if self.buckets.is_empty() {
            return false;
        }
        let mut cur = self.buckets[self.bucket(pos)].0;
        while cur != Self::EMPTY {
            let (entry, next) = self.entries[cur as usize];
            if entry == pos {
                return true;
            }
            cur = next;
        }
        false
    }

    fn insert(&mut self, pos: [i32; 3]) {
        if self.buckets.is_empty() {
            self.buckets = vec![(Self::EMPTY, Self::EMPTY, 0); 16];
            self.first_bucket = 16;
        }
        let bucket = self.bucket(pos);
        let mut cur = self.buckets[bucket].0;
        while cur != Self::EMPTY {
            let (entry, next) = self.entries[cur as usize];
            if entry == pos {
                return;
            }
            cur = next;
        }
        let idx = if self.free == Self::EMPTY {
            self.entries.push((pos, Self::EMPTY));
            self.entries.len() as u32 - 1
        } else {
            let idx = self.free;
            self.free = self.entries[idx as usize].1;
            self.entries[idx as usize] = (pos, Self::EMPTY);
            idx
        };
        let slot = &mut self.buckets[bucket];
        if slot.0 == Self::EMPTY {
            slot.0 = idx;
            slot.1 = idx;
        } else {
            let tail = slot.1;
            self.entries[tail as usize].1 = idx;
            slot.1 = idx;
        }
        slot.2 += 1;
        let bucket_len = slot.2;
        self.len += 1;
        self.first_bucket = self.first_bucket.min(bucket);
        if self.len > self.buckets.len() * 3 / 4 || (self.buckets.len() < 64 && bucket_len > 8) {
            let new_cap = self.buckets.len() * 2;
            let old = std::mem::replace(
                &mut self.buckets,
                vec![(Self::EMPTY, Self::EMPTY, 0); new_cap],
            );
            self.first_bucket = new_cap;
            for (head, _, _) in old {
                let mut cur = head;
                while cur != Self::EMPTY {
                    let (entry, next) = self.entries[cur as usize];
                    self.entries[cur as usize].1 = Self::EMPTY;
                    let b = self.bucket(entry);
                    let slot = &mut self.buckets[b];
                    if slot.0 == Self::EMPTY {
                        slot.0 = cur;
                        slot.1 = cur;
                    } else {
                        let tail = slot.1;
                        self.entries[tail as usize].1 = cur;
                        slot.1 = cur;
                    }
                    slot.2 += 1;
                    self.first_bucket = self.first_bucket.min(b);
                    cur = next;
                }
            }
        }
    }

    fn iter(&self) -> impl Iterator<Item = [i32; 3]> + '_ {
        let entries = &self.entries;
        self.buckets.iter().flat_map(move |&(head, _, _)| {
            let mut cur = head;
            std::iter::from_fn(move || {
                if cur == Self::EMPTY {
                    return None;
                }
                let (pos, next) = entries[cur as usize];
                cur = next;
                Some(pos)
            })
        })
    }

    /// Takes out the first position in iteration order. The set must not
    /// be empty.
    fn pop_first(&mut self) -> [i32; 3] {
        while self.buckets[self.first_bucket].0 == Self::EMPTY {
            self.first_bucket += 1;
        }
        let slot = &mut self.buckets[self.first_bucket];
        let head = slot.0;
        let (pos, next) = self.entries[head as usize];
        slot.0 = next;
        if next == Self::EMPTY {
            slot.1 = Self::EMPTY;
        }
        slot.2 -= 1;
        self.len -= 1;
        self.entries[head as usize].1 = self.free;
        self.free = head;
        pos
    }
}

/// Where foliage grows: a point near the trunk's top, how much wider or
/// narrower than usual, and whether the trunk there is two by two.
struct Attachment {
    pos: [i32; 3],
    radius_offset: i32,
    double: bool,
}

#[derive(Debug)]
enum Trunk {
    Straight {
        base: i32,
        a: i32,
        b: i32,
    },
    /// Two by two, bending one way near the top, with short branches
    /// hanging around it.
    DarkOak {
        base: i32,
        a: i32,
        b: i32,
    },
    /// A tall trunk with branches out to clusters of leaves around a
    /// rounded crown.
    Fancy {
        base: i32,
        a: i32,
        b: i32,
    },
    Extra {
        base: i32,
        a: i32,
        b: i32,
        shape: Box<ExtraTrunk>,
    },
    Unsupported,
}

impl Trunk {
    fn parse(json: &Value) -> Self {
        let int = |key: &str| json[key].as_i64().unwrap_or(0) as i32;
        let (base, a, b) = (
            int("base_height"),
            int("height_rand_a"),
            int("height_rand_b"),
        );
        match json["type"].as_str().expect("a trunk placer type") {
            "minecraft:straight_trunk_placer" => Self::Straight { base, a, b },
            "minecraft:dark_oak_trunk_placer" => Self::DarkOak { base, a, b },
            "minecraft:fancy_trunk_placer" => Self::Fancy { base, a, b },
            kind => ExtraTrunk::parse(kind, json).map_or(Self::Unsupported, |shape| Self::Extra {
                base,
                a,
                b,
                shape: Box::new(shape),
            }),
        }
    }

    fn height(&self, random: &mut FeatureRandom) -> i32 {
        match self {
            Self::Straight { base, a, b }
            | Self::DarkOak { base, a, b }
            | Self::Fancy { base, a, b }
            | Self::Extra { base, a, b, .. } => base + random.below(a + 1) + random.below(b + 1),
            Self::Unsupported => 0,
        }
    }

    fn can_grow_through(&self, state: BlockState) -> bool {
        replaceable(state)
            || matches!(self, Self::Extra { shape, .. } if shape.can_grow_through(state))
    }

    fn place<L: FeatureWorld>(
        &self,
        growth: &mut Growth<'_, L>,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
        height: i32,
        tree: &Tree,
    ) -> Vec<Attachment> {
        match self {
            Self::Straight { .. } => {
                growth.soil(random, tree, [x, y - 1, z]);
                for dy in 0..height {
                    growth.log(random, tree, [x, y + dy, z], None);
                }
                vec![Attachment {
                    pos: [x, y + height, z],
                    radius_offset: 0,
                    double: false,
                }]
            }
            Self::DarkOak { .. } => {
                let square = [[0, 0], [1, 0], [0, 1], [1, 1]];
                for [dx, dz] in square {
                    growth.soil(random, tree, [x + dx, y - 1, z + dz]);
                }
                let [sx, sz] = HORIZONTAL[random.below(4) as usize];
                let bend_from = height - random.below(4);
                let mut bends = 2 - random.below(3);
                let (mut cx, mut cz) = (x, z);
                for dy in 0..height {
                    if dy >= bend_from && bends > 0 {
                        cx += sx;
                        cz += sz;
                        bends -= 1;
                    }
                    if air_or_leaves(growth.get([cx, y + dy, cz])) {
                        for [dx, dz] in square {
                            growth.log(random, tree, [cx + dx, y + dy, cz + dz], None);
                        }
                    }
                }
                let mut attachments = vec![Attachment {
                    pos: [cx, y + height, cz],
                    radius_offset: 0,
                    double: true,
                }];
                for bx in -1..=2 {
                    for bz in -1..=2 {
                        if (0..=1).contains(&bx) && (0..=1).contains(&bz) || random.below(3) != 0 {
                            continue;
                        }
                        let length = random.below(3) + 2;
                        for i in 0..length {
                            growth.log(random, tree, [x + bx, y + height - 2 - i, z + bz], None);
                        }
                        attachments.push(Attachment {
                            pos: [x + bx, y + height - 1, z + bz],
                            radius_offset: 0,
                            double: false,
                        });
                    }
                }
                attachments
            }
            Self::Fancy { .. } => fancy(growth, random, [x, y, z], height, tree),
            Self::Extra { shape, .. } => shape.place(growth, random, [x, y, z], height, tree),
            Self::Unsupported => Vec::new(),
        }
    }
}

/// The fancy trunk, measured with `tools/feature-probe place`. The crown is
/// a sphere-like shape `height + 2` tall. Each layer from six below its top
/// down to three tenths of the way up gets one cluster of leaves, at a
/// random angle and a random distance out to half the crown's width there.
/// A cluster needs a free column for its leaves and a free line back to the
/// trunk. Its branch leaves the trunk at most 0.618 of the way up, lower
/// the further out the cluster is. Clusters whose branch would leave below
/// a fifth of the way up are dropped. A cluster on the trunk whose leaves
/// reach the top of the crown always comes first.
fn fancy<L: FeatureWorld>(
    growth: &mut Growth<'_, L>,
    random: &mut FeatureRandom,
    [x, y, z]: [i32; 3],
    height: i32,
    tree: &Tree,
) -> Vec<Attachment> {
    growth.soil(random, tree, [x, y - 1, z]);
    let crown = height + 2;
    let crown_f = f64::from(crown);
    let trunk_top = y + (crown_f * 0.618) as i32;
    let half = crown_f / 2.0;
    // Each cluster with the height its branch leaves the trunk.
    let mut clusters = vec![([x, y + crown - 5, z], trunk_top)];
    for dy in (0..=crown - 6).rev() {
        if f64::from(dy + 1) < crown_f * 0.3 {
            continue;
        }
        let across = half - f64::from(dy + 1);
        let width = (half * half - across * across).sqrt() * 0.5;
        let out = width * (f64::from(random.next_f32()) + 0.328);
        let angle = f64::from(random.next_f32()) * std::f64::consts::TAU;
        let node = [
            x + (out * angle.sin() + 0.5).floor() as i32,
            y + dy,
            z + (out * angle.cos() + 0.5).floor() as i32,
        ];
        let free = |p: [i32; 3]| {
            let state = growth.get(p);
            replaceable(state) || is_log(state)
        };
        if !line(node, [node[0], node[1] + 5, node[2]]).all(free) {
            continue;
        }
        let reach = f64::from((node[0] - x).pow(2) + (node[2] - z).pow(2)).sqrt();
        let base_y = ((f64::from(node[1]) - reach * 0.381).floor() as i32).min(trunk_top);
        if line([x, base_y, z], node).all(free) {
            clusters.push((node, base_y));
        }
    }
    for dy in 0..=trunk_top - y {
        growth.log(random, tree, [x, y + dy, z], None);
    }
    // Clusters too low for a branch get no leaves either.
    clusters.retain(|&(_, base_y)| f64::from(base_y - y) >= crown_f * 0.2);
    for &(node, base_y) in &clusters {
        let base = [x, base_y, z];
        for p in line(base, node) {
            let (dx, dz) = ((p[0] - x).abs(), (p[2] - z).abs());
            let axis = match dx.max(dz) {
                0 => "y",
                most if most == dx => "x",
                _ => "z",
            };
            growth.log(random, tree, p, Some(axis));
        }
    }
    clusters
        .into_iter()
        .map(|(pos, _)| Attachment {
            pos,
            radius_offset: 0,
            double: false,
        })
        .collect()
}

/// The blocks on a straight line from `from` to `to`, both included, one
/// per step along the longest axis.
fn line(from: [i32; 3], to: [i32; 3]) -> impl Iterator<Item = [i32; 3]> {
    let delta = [0, 1, 2].map(|i| to[i] - from[i]);
    let steps = delta.iter().map(|d| d.abs()).max().unwrap_or(0);
    (0..=steps).map(move |i| {
        [0, 1, 2].map(|k| {
            let along = if steps == 0 {
                0.0
            } else {
                f64::from(delta[k]) * f64::from(i) / f64::from(steps)
            };
            from[k] + (along + 0.5).floor() as i32
        })
    })
}

/// North, east, south, west as x and z steps: the order a random
/// horizontal direction is drawn from.
const HORIZONTAL: [[i32; 2]; 4] = [[0, -1], [1, 0], [0, 1], [-1, 0]];

pub(crate) fn air_or_leaves(state: BlockState) -> bool {
    static TAG: OnceLock<Blocks> = OnceLock::new();
    state.data().is_air()
        || TAG
            .get_or_init(|| Blocks::tag("minecraft:leaves"))
            .contains(state)
}

#[derive(Debug)]
enum Foliage {
    /// Round layers, the top two narrower, with corners left out at random.
    Blob {
        radius: IntProvider,
        offset: IntProvider,
        height: i32,
    },
    /// Rings that widen downwards and start again narrow.
    Spruce {
        radius: IntProvider,
        offset: IntProvider,
        trunk_height: IntProvider,
    },
    /// A narrow cone: rings widening by one a layer down from a point, the
    /// bottom ring a step narrower again.
    Pine {
        radius: IntProvider,
        offset: IntProvider,
        height: IntProvider,
    },
    /// A wide flat crown over a two by two trunk, and a small one over
    /// each branch.
    DarkOak {
        radius: IntProvider,
        offset: IntProvider,
    },
    /// Round layers, one wider in the middle than at the top and bottom.
    Fancy {
        radius: IntProvider,
        offset: IntProvider,
        height: i32,
    },
    Extra {
        radius: IntProvider,
        offset: IntProvider,
        shape: ExtraFoliage,
    },
    Unsupported,
}

impl Foliage {
    fn parse(json: &Value) -> Self {
        let int = |key: &str| IntProvider::parse(&json[key]);
        match json["type"].as_str().expect("a foliage placer type") {
            "minecraft:blob_foliage_placer" => Self::Blob {
                radius: int("radius"),
                offset: int("offset"),
                height: json["height"].as_i64().expect("a height") as i32,
            },
            "minecraft:spruce_foliage_placer" => Self::Spruce {
                radius: int("radius"),
                offset: int("offset"),
                trunk_height: int("trunk_height"),
            },
            "minecraft:dark_oak_foliage_placer" => Self::DarkOak {
                radius: int("radius"),
                offset: int("offset"),
            },
            "minecraft:fancy_foliage_placer" => Self::Fancy {
                radius: int("radius"),
                offset: int("offset"),
                height: json["height"].as_i64().expect("a height") as i32,
            },
            "minecraft:pine_foliage_placer" => Self::Pine {
                radius: int("radius"),
                offset: int("offset"),
                height: int("height"),
            },
            kind => {
                ExtraFoliage::parse(kind, json).map_or(Self::Unsupported, |shape| Self::Extra {
                    radius: int("radius"),
                    offset: int("offset"),
                    shape,
                })
            }
        }
    }

    fn height(&self, random: &mut FeatureRandom, trunk: i32) -> i32 {
        match self {
            Self::Blob { height, .. } | Self::Fancy { height, .. } => *height,
            Self::Spruce { trunk_height, .. } => (trunk - trunk_height.sample(random)).max(4),
            Self::Pine { height, .. } => height.sample(random),
            Self::DarkOak { .. } => 4,
            Self::Extra { shape, .. } => shape.height(random),
            Self::Unsupported => 0,
        }
    }

    /// The foliage's radius, for a trunk and foliage of these heights.
    fn radius(&self, random: &mut FeatureRandom, trunk: i32, foliage: i32) -> i32 {
        match self {
            Self::Blob { radius, .. }
            | Self::Fancy { radius, .. }
            | Self::Spruce { radius, .. }
            | Self::DarkOak { radius, .. }
            | Self::Extra { radius, .. } => radius.sample(random),
            Self::Pine { radius, .. } => {
                radius.sample(random) + random.below((trunk - foliage + 1).max(1))
            }
            Self::Unsupported => 0,
        }
    }

    fn place<L: FeatureWorld>(
        &self,
        growth: &mut Growth<'_, L>,
        random: &mut FeatureRandom,
        tree: &Tree,
        at: &Attachment,
        height: i32,
        radius: i32,
    ) {
        match self {
            Self::Blob { offset, .. } => {
                let offset = offset.sample(random);
                for dy in (offset - height..=offset).rev() {
                    let r = (radius + at.radius_offset - 1 - dy / 2).max(0);
                    layer(growth, random, tree, at, r, dy, |random, _, [dx, dz], r| {
                        dx == r && dz == r && (random.below(2) == 0 || dy == 0)
                    });
                }
            }
            Self::Spruce { offset, .. } => {
                let offset = offset.sample(random);
                let mut r = random.below(2);
                let mut widest = 1;
                let mut restart = 0;
                for dy in (-height..=offset).rev() {
                    layer(growth, random, tree, at, r, dy, |_, _, [dx, dz], r| {
                        dx == r && dz == r && r > 0
                    });
                    if r >= widest {
                        r = restart;
                        restart = 1;
                        widest = (widest + 1).min(radius + at.radius_offset);
                    } else {
                        r += 1;
                    }
                }
            }
            Self::Pine { offset, .. } => {
                let offset = offset.sample(random);
                let radius = radius + at.radius_offset;
                for i in 0..=height {
                    let r = if i < height {
                        radius.min(i)
                    } else {
                        radius.min(height - 1) - 1
                    };
                    layer(
                        growth,
                        random,
                        tree,
                        at,
                        r,
                        offset - i,
                        |_, _, [dx, dz], r| dx == r && dz == r && r > 0,
                    );
                }
            }
            Self::DarkOak { offset, .. } => {
                let dy = offset.sample(random);
                let r = radius + at.radius_offset;
                let corner = |[dx, dz]: [i32; 2], r: i32| dx.abs() >= r && dz.abs() >= r;
                if at.double {
                    layer(growth, random, tree, at, r + 2, dy - 2, |_, _, _, _| false);
                    layer(growth, random, tree, at, r + 3, dy - 1, |_, raw, _, r| {
                        corner(raw, r)
                    });
                    layer(growth, random, tree, at, r + 2, dy, |_, _, [dx, dz], r| {
                        dx + dz > r
                    });
                    if random.next_bool() {
                        layer(growth, random, tree, at, r, dy + 1, |_, _, _, _| false);
                    }
                } else {
                    layer(growth, random, tree, at, r + 2, dy - 1, |_, raw, _, r| {
                        corner(raw, r)
                    });
                    layer(growth, random, tree, at, r + 1, dy, |_, _, _, _| false);
                }
            }
            Self::Fancy { offset, .. } => {
                let offset = offset.sample(random);
                let bottom = offset - height;
                for dy in (bottom..=offset).rev() {
                    let wider = i32::from(dy != offset && dy != bottom);
                    let r = radius + at.radius_offset + wider;
                    // Outside the circle through the middle of the blocks.
                    layer(growth, random, tree, at, r, dy, |_, _, [dx, dz], r| {
                        (2 * dx + 1).pow(2) + (2 * dz + 1).pow(2) > 4 * r * r
                    });
                }
            }
            Self::Extra { offset, shape, .. } => {
                let offset = offset.sample(random);
                shape.place(growth, random, tree, at, height, radius, offset);
            }
            Self::Unsupported => {}
        }
    }
}

/// One square layer of leaves `dy` above the attachment, `r` out from the
/// trunk, leaving out the positions `skip` picks. `skip` gets the offset
/// along x and z, and the distance out from the trunk, which for two by two
/// trunks counts from the nearer side.
fn layer<L: FeatureWorld>(
    growth: &mut Growth<'_, L>,
    random: &mut FeatureRandom,
    tree: &Tree,
    at: &Attachment,
    r: i32,
    dy: i32,
    mut skip: impl FnMut(&mut FeatureRandom, [i32; 2], [i32; 2], i32) -> bool,
) {
    let extra = i32::from(at.double);
    let [x, y, z] = at.pos;
    let fold = |d: i32| if at.double && d > 0 { d - 1 } else { d.abs() };
    for dx in -r..=r + extra {
        for dz in -r..=r + extra {
            if skip(random, [dx, dz], [fold(dx), fold(dz)], r) {
                continue;
            }
            growth.leaf(random, tree, [x + dx, y + dy, z + dz]);
        }
    }
}

/// How much room a tree needs around its trunk, by layer.
#[derive(Debug)]
enum Size {
    Two {
        limit: i32,
        lower: i32,
        upper: i32,
        min_clipped: Option<i32>,
    },
    Three {
        limit: i32,
        upper_limit: i32,
        lower: i32,
        middle: i32,
        upper: i32,
        min_clipped: Option<i32>,
    },
}

impl Size {
    fn parse(json: &Value) -> Self {
        let int = |key: &str, default: i64| {
            json.get(key).and_then(Value::as_i64).unwrap_or(default) as i32
        };
        let min_clipped = json
            .get("min_clipped_height")
            .and_then(Value::as_i64)
            .map(|v| v as i32);
        match json["type"].as_str().expect("a feature size type") {
            "minecraft:three_layers_feature_size" => Self::Three {
                limit: int("limit", 1),
                upper_limit: int("upper_limit", 1),
                lower: int("lower_size", 0),
                middle: int("middle_size", 1),
                upper: int("upper_size", 1),
                min_clipped,
            },
            _ => Self::Two {
                limit: int("limit", 1),
                lower: int("lower_size", 0),
                upper: int("upper_size", 1),
                min_clipped,
            },
        }
    }

    fn radius(&self, height: i32, dy: i32) -> i32 {
        match *self {
            Self::Two {
                limit,
                lower,
                upper,
                ..
            } => {
                if dy < limit {
                    lower
                } else {
                    upper
                }
            }
            Self::Three {
                limit,
                upper_limit,
                lower,
                middle,
                upper,
                ..
            } => {
                if dy < limit {
                    lower
                } else if dy >= height - upper_limit {
                    upper
                } else {
                    middle
                }
            }
        }
    }

    fn min_clipped(&self) -> Option<i32> {
        match self {
            Self::Two { min_clipped, .. } | Self::Three { min_clipped, .. } => *min_clipped,
        }
    }
}

/// Extras placed once a tree's trunk and foliage are in.
#[derive(Debug)]
enum Decorator {
    /// A bee nest under the lowest leaves, beside the trunk, facing south.
    Beehive(f32),
    /// Blocks scattered on the ground around the trunk.
    PlaceOnGround {
        tries: i32,
        radius: i32,
        height: i32,
        provider: StateProvider,
    },
    /// Vines on the sides of logs, each side two times in three.
    TrunkVine,
    /// A block beside some logs, in random order.
    AttachedToLogs {
        probability: f32,
        directions: Box<[Direction]>,
        provider: StateProvider,
    },
    Extra(Box<ExtraDecorator>),
    /// Kinds not done yet. They place nothing.
    Unsupported,
}

impl Decorator {
    fn parse(json: &Value, registries: &Registries<'_>) -> Self {
        let int = |key: &str, default: i64| {
            json.get(key).and_then(Value::as_i64).unwrap_or(default) as i32
        };
        match json["type"].as_str().expect("a decorator type") {
            "minecraft:beehive" => {
                Self::Beehive(json["probability"].as_f64().expect("a probability") as f32)
            }
            "minecraft:trunk_vine" => Self::TrunkVine,
            "minecraft:attached_to_logs" => Self::AttachedToLogs {
                probability: json["probability"].as_f64().expect("a probability") as f32,
                directions: json["directions"]
                    .as_array()
                    .expect("directions")
                    .iter()
                    .map(|d| Direction::parse(d.as_str().unwrap()))
                    .collect(),
                provider: registries.provider(&json["block_provider"]),
            },
            "minecraft:place_on_ground" => Self::PlaceOnGround {
                tries: int("tries", 128),
                radius: int("radius", 2),
                height: int("height", 1),
                provider: registries.provider(&json["block_state_provider"]),
            },
            kind => ExtraDecorator::parse(kind, json, registries)
                .map_or(Self::Unsupported, |extra| Self::Extra(Box::new(extra))),
        }
    }

    fn place<L: FeatureWorld>(
        &self,
        growth: &mut Growth<'_, L>,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
    ) {
        match self {
            Self::Beehive(chance) => {
                if random.next_f32() >= *chance {
                    return;
                }
                let Some(low) = growth.logs.iter().map(|p| p[1]).min() else {
                    return;
                };
                let y = match growth.lowest_leaf {
                    Some(y) => (y - 1).max(low + 1),
                    None => {
                        let high = growth.logs.iter().map(|p| p[1]).max().unwrap_or(low);
                        (low + 1 + random.below(3)).min(high)
                    }
                };
                let mut candidates: Vec<_> = growth
                    .logs
                    .iter()
                    .filter(|p| p[1] == y)
                    .flat_map(|[x, y, z]| [[x + 1, y, z], [x, y, z + 1], [x - 1, y, z]])
                    .collect();
                java_shuffle(&mut candidates, random);
                for nest in candidates {
                    if growth.get(nest).data().is_air()
                        && growth.get([nest[0], nest[1], nest[2] + 1]).data().is_air()
                    {
                        growth.set(
                            nest,
                            *BEE_NEST.get_or_init(|| {
                                crate::block::state(&serde_json::json!({
                                    "id": "minecraft:bee_nest",
                                    "properties": {"facing": "south", "honey_level": "0"}
                                }))
                            }),
                        );
                        let bees: Vec<_> = (0..2 + random.below(2))
                            .map(|_| {
                                Tag::compound(
                                    Compound::new()
                                        .with(
                                            "entity_data",
                                            Compound::new().with("id", "minecraft:bee"),
                                        )
                                        .with("min_ticks_in_hive", 600)
                                        .with("ticks_in_hive", random.below(599)),
                                )
                            })
                            .collect();
                        growth.level.set_block_entity(
                            nest,
                            "minecraft:beehive",
                            Compound::new().with("bees", Tag::list(bees)),
                        );
                        return;
                    }
                }
            }
            Self::PlaceOnGround {
                tries,
                radius,
                height,
                provider,
            } => {
                // A two-by-two trunk may only manage one or two logs at its
                // foot on a slope. The draws use the footprint it placed.
                let Some(&TrunkBase {
                    y,
                    x: [min_x, max_x],
                    z: [min_z, max_z],
                }) = growth.trunk_base.as_ref()
                else {
                    return;
                };
                for _ in 0..*tries {
                    let dx = random.below(2 * radius + 1 + max_x - min_x) - radius;
                    let dy = random.below(2 * height + 1) - height;
                    let dz = random.below(2 * radius + 1 + max_z - min_z) - radius;
                    // The scatter starts above the lowest write. Existing soil
                    // that the tree kept is not part of that footprint.
                    let pos = [min_x + dx, y + 1 + dy, min_z + dz];
                    let here = growth.get(pos);
                    let below = growth.get([pos[0], pos[1] - 1, pos[2]]);
                    if (here.data().is_air() || here.block() == glowberry_data::block::VINE.block())
                        && crate::block::is_full_occluder(below)
                        && pos[1]
                            >= growth.level.height(
                                Heightmap::MotionBlockingNoLeaves,
                                pos[0],
                                pos[2],
                            )
                        && let Some(state) = provider.pick(growth.level, random, pos)
                    {
                        growth.set(pos, state);
                    }
                }
            }
            Self::TrunkVine => {
                let mut logs: Vec<_> = growth.logs.iter().collect();
                logs.sort_by_key(|pos| pos[1]);
                for log in logs {
                    for side in [
                        Direction::West,
                        Direction::East,
                        Direction::North,
                        Direction::South,
                    ] {
                        if random.below(3) == 0 {
                            continue;
                        }
                        let [dx, dy, dz] = side.offset();
                        let pos = [log[0] + dx, log[1] + dy, log[2] + dz];
                        if growth.get(pos).data().is_air() {
                            growth.set(pos, vine(side.opposite()));
                        }
                    }
                }
            }
            Self::AttachedToLogs {
                probability,
                directions,
                provider,
            } => {
                let mut logs: Vec<_> = growth.logs.iter().collect();
                java_shuffle(&mut logs, random);
                for log in logs {
                    let [dx, dy, dz] =
                        directions[random.below(directions.len() as i32) as usize].offset();
                    if random.next_f32() >= *probability {
                        continue;
                    }
                    let pos = [log[0] + dx, log[1] + dy, log[2] + dz];
                    if growth.get(pos).data().is_air()
                        && let Some(state) = provider.pick(growth.level, random, pos)
                    {
                        growth.set(pos, state);
                    }
                }
            }
            Self::Extra(extra) => extra.place(growth, random, [x, y, z]),
            Self::Unsupported => {}
        }
    }
}

/// A vine hanging on the side of a block that lies `towards` it.
fn vine(towards: Direction) -> BlockState {
    let vine = glowberry_data::BlockId::from_name("minecraft:vine")
        .unwrap()
        .default_state();
    vine.with_str(towards.name(), "true")
        .expect("vines have every side")
}

/// Shuffles as Java's `Collections.shuffle` does with a given random.
fn java_shuffle<T>(items: &mut [T], random: &mut FeatureRandom) {
    for i in (1..items.len()).rev() {
        let j = random.below(i as i32 + 1) as usize;
        items.swap(i, j);
    }
}

static BEE_NEST: OnceLock<BlockState> = OnceLock::new();

/// A fallen tree: a stump, and a log lying on the ground a little way off,
/// if there is ground for all of it within a few blocks down.
#[derive(Debug)]
pub struct Fallen {
    trunk: StateProvider,
    length: IntProvider,
    stump: Box<[Decorator]>,
    log: Box<[Decorator]>,
}

impl Fallen {
    pub fn parse(json: &Value, registries: &Registries<'_>) -> Self {
        let decorators = |key: &str| -> Box<[Decorator]> {
            json.get(key)
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .map(|d| Decorator::parse(d, registries))
                        .collect()
                })
                .unwrap_or_default()
        };
        Self {
            trunk: registries.provider(&json["trunk_provider"]),
            length: IntProvider::parse(&json["log_length"]),
            stump: decorators("stump_decorators"),
            log: decorators("log_decorators"),
        }
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        origin: [i32; 3],
    ) -> bool {
        let Some(stump) = self.trunk.pick(level, random, origin) else {
            return false;
        };
        let [x, y, z] = origin;
        level.set_block(x, y, z, stump);
        let mut growth = Growth::new(level, origin);
        growth.fallen = true;
        growth.record_trunk(origin);
        for decorator in &self.stump {
            decorator.place(&mut growth, random, origin);
        }
        let direction = Direction::HORIZONTAL[random.below(4) as usize];
        let length = self.length.sample(random);
        let gap = random.below(2) + 2;
        let [dx, _, dz] = direction.offset();
        let along = |i: i32, y: i32| [x + dx * (gap + i), y, z + dz * (gap + i)];
        let level = growth.level;
        // Free, with ground under it.
        fn fits(level: &impl FeatureWorld, [x, y, z]: [i32; 3]) -> bool {
            replaceable(level.block(x, y, z))
                && crate::block::supports_on(level.block(x, y - 1, z), Direction::Up)
        }
        let mut y = y + 1;
        for _ in 0..6 {
            if fits(level, along(0, y)) {
                break;
            }
            y -= 1;
        }
        let count = length - 2;
        // A fallen log tolerates up to two consecutive overhanging blocks.
        let mut unsupported = 0;
        for i in 0..count {
            let pos = along(i, y);
            if !replaceable(level.block(pos[0], pos[1], pos[2])) {
                return true;
            }
            if crate::block::supports_on(level.block(pos[0], pos[1] - 1, pos[2]), Direction::Up) {
                unsupported = 0;
            } else {
                unsupported += 1;
                if unsupported > 2 {
                    return true;
                }
            }
        }
        let axis = if dx != 0 { "x" } else { "z" };
        let mut growth = Growth::new(level, origin);
        growth.fallen = true;
        for i in 0..count {
            let pos = along(i, y);
            if let Some(state) = self.trunk.pick(growth.level, random, pos) {
                growth.set(pos, state.with_str("axis", axis).unwrap_or(state));
                growth.record_trunk(pos);
            }
        }
        for decorator in &self.log {
            decorator.place(&mut growth, random, origin);
        }
        true
    }
}

#[cfg(test)]
mod java_set_tests {
    use super::JavaSet;

    #[test]
    fn popped_slots_are_reused() {
        let mut set = JavaSet::default();
        for i in 0..4096 {
            set.insert([i, 0, 0]);
            assert_eq!(set.pop_first(), [i, 0, 0]);
        }
        assert!(set.entries.capacity() <= 16, "{}", set.entries.capacity());
    }

    #[test]
    fn one_bucket_counter_passes_u16() {
        // Start at 64 buckets so the crowded bucket doesn't trigger a resize,
        // which would recount it.
        let mut set = JavaSet {
            buckets: vec![(JavaSet::EMPTY, JavaSet::EMPTY, 0); 64],
            first_bucket: 64,
            ..JavaSet::default()
        };
        // x = -31 * y makes every position hash to 0, so all share a bucket.
        set.insert([0, 0, 0]);
        // Pretend the bucket is one short of a u16's range, as a long chain
        // would leave it, then add two more.
        set.buckets[0].2 = u32::from(u16::MAX);
        set.insert([-31, 1, 0]);
        set.insert([-62, 2, 0]);
        assert_eq!(set.buckets[0].2, u32::from(u16::MAX) + 2);
        assert_eq!(set.pop_first(), [0, 0, 0]);
    }
}
