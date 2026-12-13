//! Features only the Nether has: huge fungi, the blobs of basalt and
//! blackstone in netherrack, the lava pools and basalt columns of the
//! basalt deltas, and the basalt pillars of the soul sand valley.
//!
//! Worked out from `tools/feature-probe place` traces, one draw and one
//! read at a time, and checked on the `places/nether.txt` experiments.

use glowberry_data::{BlockId, BlockState, block};
use serde_json::Value;

use crate::{
    block::{Blocks, Direction},
    decoration::FeatureWorld,
    feature::{InBiome, Placed, Registries},
    predicate::BlockPredicate,
    provider::StateProvider,
    random::FeatureRandom,
    value::IntProvider,
};

/// One fungus in this many grows to twice its height.
const TALL_ODDS: i32 = 12;
/// The chance of a fungus three stems wide.
const WIDE_CHANCE: f32 = 0.06;
/// How often a wide stem's corner columns get a block.
const CORNER_STEM_CHANCE: f32 = 0.1;
/// The chance of a block hanging from the hat's rim, where nothing is under it.
const DRIP_CHANCE: f32 = 0.15;
/// One hanging block in this many, on a crimson fungus, grows vines.
const DRIP_VINE_ODDS: i32 = 11;
/// The youngest tip a hat's weeping vines end in, and how many ages it may be.
const VINE_TIP_AGE: i32 = 23;
const VINE_TIP_AGES: i32 = 3;

/// A huge crimson or warped fungus: a stem, and a hat over its top with
/// shroomlights in it. A crimson hat trails weeping vines.
#[derive(Debug)]
pub struct HugeFungus {
    planted: bool,
    base: BlockId,
    stem: BlockState,
    hat: BlockState,
    decor: BlockState,
    /// What the stem may grow through, besides anything replaceable.
    replaceable: BlockPredicate,
}

/// Where in the hat's layer a block is, which sets its odds.
struct HatOdds {
    decor: f32,
    hat: f32,
    /// On a crimson fungus.
    vines: f32,
}

const INSIDE: HatOdds = HatOdds {
    decor: 0.1,
    hat: 0.2,
    vines: 0.1,
};
const CORNER: HatOdds = HatOdds {
    decor: 0.01,
    hat: 0.7,
    vines: 0.083,
};
const EDGE: HatOdds = HatOdds {
    decor: 0.0005,
    hat: 0.98,
    vines: 0.07,
};

impl HugeFungus {
    pub fn parse(json: &Value) -> Self {
        let state = |key: &str| crate::block::state(&json[key]);
        Self {
            planted: json["planted"].as_bool().unwrap_or(false),
            base: state("valid_base_block").block(),
            stem: state("stem_state"),
            hat: state("hat_state"),
            decor: state("decor_state"),
            replaceable: BlockPredicate::parse(&json["replaceable_blocks"]),
        }
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        origin: [i32; 3],
    ) -> bool {
        let [x, y, z] = origin;
        if level.block(x, y - 1, z).block() != self.base {
            return false;
        }
        let mut height = 4 + random.below(10);
        if random.below(TALL_ODDS) == 0 {
            height *= 2;
        }
        // A planted fungus can grow above the generator's ceiling. It
        // always has a single stem, without spending a draw on its width.
        if !self.planted && y + height >= level.generation().max_y {
            return false;
        }
        let wide = !self.planted && random.next_f32() < WIDE_CHANCE;
        level.set_block(x, y, z, block::AIR);
        self.grow_stem(level, random, origin, height, wide);
        self.grow_hat(level, random, origin, height, wide);
        true
    }

    fn grow_stem(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
        height: i32,
        wide: bool,
    ) {
        let reach = i32::from(wide);
        for dx in -reach..=reach {
            for dz in -reach..=reach {
                let corner = wide && dx != 0 && dz != 0;
                for dy in 0..height {
                    let pos = [x + dx, y + dy, z + dz];
                    let open = level.block(pos[0], pos[1], pos[2]).data().is_replaceable()
                        || self.replaceable.test(level, pos);
                    if open && (!corner || random.next_f32() < CORNER_STEM_CHANCE) {
                        level.set_block(pos[0], pos[1], pos[2], self.stem);
                    }
                }
            }
        }
    }

    fn grow_hat(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
        height: i32,
        wide: bool,
    ) {
        let crimson = self.hat.block() == block::NETHER_WART_BLOCK.block();
        let depth = (random.below(1 + height / 3) + 5).min(height);
        let bottom = height - depth;
        for dy in bottom..=height {
            let mut radius = if dy < height - random.below(3) { 2 } else { 1 };
            if depth > 8 && dy < bottom + 4 {
                radius = 3;
            }
            radius += i32::from(wide);
            // The lowest layers are a skirt: a ring with nothing inside.
            let skirt = dy < bottom + 3;
            for dx in -radius..=radius {
                for dz in -radius..=radius {
                    let rim = [dx.abs() == radius, dz.abs() == radius];
                    let inside = rim == [false, false] && dy != height;
                    let pos = [x + dx, y + dy, z + dz];
                    if !level.block(pos[0], pos[1], pos[2]).data().is_replaceable() {
                        continue;
                    }
                    if skirt {
                        if !inside {
                            self.drip(level, random, pos, crimson);
                        }
                        continue;
                    }
                    let odds = if inside {
                        &INSIDE
                    } else if rim == [true, true] {
                        &CORNER
                    } else {
                        &EDGE
                    };
                    self.hat_block(level, random, pos, odds, crimson);
                }
            }
        }
    }

    fn hat_block(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
        odds: &HatOdds,
        crimson: bool,
    ) {
        if random.next_f32() < odds.decor {
            level.set_block(x, y, z, self.decor);
        } else if random.next_f32() < odds.hat {
            level.set_block(x, y, z, self.hat);
            let vines = if crimson { odds.vines } else { 0.0 };
            if random.next_f32() < vines {
                weeping_vines(level, random, [x, y - 1, z]);
            }
        }
    }

    /// A block of the skirt: it continues one under it, or starts by chance.
    fn drip(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
        crimson: bool,
    ) {
        if level.block(x, y - 1, z).block() == self.hat.block() {
            level.set_block(x, y, z, self.hat);
        } else if random.next_f32() < DRIP_CHANCE {
            level.set_block(x, y, z, self.hat);
            if crimson && random.below(DRIP_VINE_ODDS) == 0 {
                weeping_vines(level, random, [x, y - 1, z]);
            }
        }
    }
}

/// Weeping vines hanging from `top` down through air, ending in a tip.
fn weeping_vines(level: &mut impl FeatureWorld, random: &mut FeatureRandom, [x, top, z]: [i32; 3]) {
    let is_air = |level: &dyn FeatureWorld, y: i32| level.block(x, y, z).data().is_air();
    if !is_air(level, top) {
        return;
    }
    let mut length = 1 + random.below(5);
    if random.below(7) == 0 {
        length *= 2;
    }
    for step in 0..=length {
        let y = top - step;
        if !is_air(level, y) {
            continue;
        }
        if step == length || !is_air(level, y - 1) {
            let age = VINE_TIP_AGE + random.below(VINE_TIP_AGES);
            let tip = block::WEEPING_VINES
                .with_str("age", &age.to_string())
                .expect("weeping vines have an age");
            level.set_block(x, y, z, tip);
            return;
        }
        level.set_block(x, y, z, block::WEEPING_VINES_PLANT);
    }
}

/// The offsets within `reach` of the origin on each axis, nearest first by
/// taxicab distance and no further than `limit`. Within a distance they go
/// by x, then y, with the positive z before the negative.
fn nearest_first(reach: [i32; 3], limit: i32) -> impl Iterator<Item = [i32; 3]> {
    (0..=limit).flat_map(move |distance| {
        let across = distance.min(reach[0]);
        (-across..=across).flat_map(move |x| {
            let left = distance - x.abs();
            let up = left.min(reach[1]);
            (-up..=up).flat_map(move |y| {
                let z = left - y.abs();
                let both = [[x, y, z], [x, y, -z]];
                both.into_iter().take(match z {
                    0 => 1,
                    z if z <= reach[2] => 2,
                    _ => 0,
                })
            })
        })
    })
}

/// A blob of one block swapped for another: basalt or blackstone in the
/// netherrack of the basalt deltas.
#[derive(Debug)]
pub struct ReplaceBlob {
    target: BlockId,
    state: BlockState,
    radius: IntProvider,
}

impl ReplaceBlob {
    pub fn parse(json: &Value) -> Self {
        Self {
            target: crate::block::state(&json["target"]).block(),
            state: crate::block::state(&json["state"]),
            radius: IntProvider::parse(&json["radius"]),
        }
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
    ) -> bool {
        // It starts at the first target block at or under the origin, and
        // never looks at the two lowest layers.
        let floor = level.bounds().min_y + 2;
        let Some(y) = (floor..=y)
            .rev()
            .find(|&y| level.block(x, y, z).block() == self.target)
        else {
            return false;
        };
        let reach = [(); 3].map(|()| self.radius.sample(random));
        let limit = reach.into_iter().max().unwrap_or(0);
        let mut placed = false;
        for [dx, dy, dz] in nearest_first(reach, limit) {
            let [x, y, z] = [x + dx, y + dy, z + dz];
            if level.block(x, y, z).block() == self.target {
                level.set_block(x, y, z, self.state);
                placed = true;
            }
        }
        placed
    }
}

/// The chance a delta has a rim at all.
const RIM_CHANCE: f64 = 0.9;

/// A pool one block deep in a floor: lava, with a rim of magma on some.
#[derive(Debug)]
pub struct Delta {
    contents: BlockState,
    rim: BlockState,
    size: IntProvider,
    rim_size: IntProvider,
    /// Blocks a pool never replaces: bedrock and what fortresses are made of.
    kept: Blocks,
}

impl Delta {
    pub fn parse(json: &Value) -> Self {
        Self {
            contents: crate::block::state(&json["contents"]),
            rim: crate::block::state(&json["rim"]),
            size: IntProvider::parse(&json["size"]),
            rim_size: IntProvider::parse(&json["rim_size"]),
            kept: Blocks::parse(&serde_json::json!([
                "minecraft:bedrock",
                "minecraft:nether_bricks",
                "minecraft:nether_brick_fence",
                "minecraft:nether_brick_stairs",
                "minecraft:nether_wart",
                "minecraft:chest",
                "minecraft:spawner",
            ])),
        }
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
    ) -> bool {
        let rimmed = random.next_f64() < RIM_CHANCE;
        let mut rim_size = || {
            if rimmed {
                self.rim_size.sample(random)
            } else {
                0
            }
        };
        let rim = [rim_size(), rim_size()];
        // A rim with no width on either axis isn't drawn at all.
        let has_rim = rim[0] != 0 && rim[1] != 0;
        let size = [(); 2].map(|()| self.size.sample(random));
        let mut placed = false;
        for [dx, _, dz] in nearest_first([size[0], 0, size[1]], size[0].max(size[1])) {
            let pos = [x + dx, y, z + dz];
            if !self.is_open(level, pos) {
                continue;
            }
            if has_rim {
                level.set_block(pos[0], pos[1], pos[2], self.rim);
                placed = true;
            }
            let inner = [pos[0] + rim[0], y, pos[2] + rim[1]];
            if self.is_open(level, inner) {
                level.set_block(inner[0], inner[1], inner[2], self.contents);
                placed = true;
            }
        }
        placed
    }

    /// Whether a block may turn into the pool: walled in on every side and
    /// underneath, with air over it.
    fn is_open(&self, level: &impl FeatureWorld, [x, y, z]: [i32; 3]) -> bool {
        let state = level.block(x, y, z);
        if state.block() == self.contents.block() || self.kept.contains(state) {
            return false;
        }
        let air = |dx: i32, dy: i32, dz: i32| level.block(x + dx, y + dy, z + dz).data().is_air();
        !air(0, -1, 0)
            && air(0, 1, 0)
            && !air(0, 0, -1)
            && !air(0, 0, 1)
            && !air(-1, 0, 0)
            && !air(1, 0, 0)
    }
}

/// A cluster of basalt columns, tallest at its middle. Each column is
/// stepped too, losing a block of height every two blocks out.
#[derive(Debug)]
pub struct Columns {
    block: BlockState,
    replaceable: BlockPredicate,
    /// What a column can't stand on.
    unsound: Blocks,
    /// What a column grows past without replacing: other columns.
    through: BlockPredicate,
    cluster_reach: i32,
    count: i32,
    column_reach: IntProvider,
    height: IntProvider,
}

impl Columns {
    pub fn parse(json: &Value) -> Self {
        let int = |key: &str| {
            json[key]
                .as_i64()
                .unwrap_or_else(|| panic!("{key} in {json}")) as i32
        };
        Self {
            block: crate::block::state(&json["block"]),
            replaceable: BlockPredicate::parse(&json["can_replace"]),
            unsound: Blocks::parse(&json["cannot_place_on"]),
            through: BlockPredicate::parse(&json["continue_through"]),
            cluster_reach: int("cluster_reach"),
            count: int("column_count"),
            column_reach: IntProvider::parse(&json["column_reach"]),
            height: IntProvider::parse(&json["height"]),
        }
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
    ) -> bool {
        if !self.stands(level, [x, y, z]) {
            return false;
        }
        let height = self.height.sample(random);
        // A short cluster is a narrow one.
        let reach = height.min(self.cluster_reach);
        for _ in 0..self.count {
            let mut offset = |reach: i32| random.below(2 * reach + 1) - reach;
            let [dx, _, dz] = [offset(reach), offset(0), offset(reach)];
            let height = height - dx.abs() - dz.abs();
            if height >= 0 {
                let width = self.column_reach.sample(random);
                self.column(level, [x + dx, y, z + dz], height + 1, width);
            }
        }
        true
    }

    /// One column: every block within `reach` of its middle on both axes
    /// gets a stack as tall as `top` less half its distance from the middle.
    fn column(&self, level: &mut impl FeatureWorld, [x, y, z]: [i32; 3], top: i32, reach: i32) {
        for dz in -reach..=reach {
            for dx in -reach..=reach {
                let [x, z] = [x + dx, z + dz];
                let away = dx.abs() + dz.abs();
                let Some(base) = self.footing(level, [x, y, z], away) else {
                    continue;
                };
                for y in base..base + top - away / 2 {
                    if self.replaceable.test(level, [x, y, z]) {
                        level.set_block(x, y, z, self.block);
                    } else if !self.through.test(level, [x, y, z]) {
                        break;
                    }
                }
            }
        }
    }

    /// Where a stack starts: the ground within `steps` blocks under an open
    /// position, or the first air within `steps` blocks of a buried one.
    /// The middle of a column has no steps to take, so it gets no stack of
    /// its own.
    fn footing(&self, level: &impl FeatureWorld, [x, y, z]: [i32; 3], steps: i32) -> Option<i32> {
        if self.replaceable.test(level, [x, y, z]) {
            return (0..steps)
                .map(|down| y - down)
                .find(|&y| self.stands(level, [x, y, z]));
        }
        for y in y..y + steps {
            let state = level.block(x, y, z);
            if state.data().is_air() {
                return Some(y);
            }
            if self.unsound.contains(state) {
                break;
            }
        }
        None
    }

    /// Whether a column block can go here with something sound under it.
    fn stands(&self, level: &impl FeatureWorld, [x, y, z]: [i32; 3]) -> bool {
        let under = level.block(x, y - 1, z);
        self.replaceable.test(level, [x, y, z])
            && !under.data().is_air()
            && !self.unsound.contains(under)
    }
}

/// A line of one block, grown a block at a time until something is in its
/// way or its luck runs out. A cap feature then runs at its last block.
#[derive(Debug)]
pub struct Pillar {
    block: BlockState,
    replaceable: BlockPredicate,
    step: [i32; 3],
    /// The chance of each further block, the first included.
    chance: f32,
    cap: Option<Box<Placed>>,
}

impl Pillar {
    pub fn parse(json: &Value, registries: &Registries<'_>) -> Self {
        Self {
            block: crate::block::state(&json["block"]),
            replaceable: BlockPredicate::parse(&json["can_replace"]),
            step: Direction::parse(json["direction"].as_str().expect("a direction")).offset(),
            chance: json
                .get("chance_to_continue")
                .and_then(Value::as_f64)
                .unwrap_or(1.0) as f32,
            cap: json
                .get("cap_feature")
                .map(|cap| Box::new(Placed::parse(cap, registries))),
        }
    }

    pub fn place<L: FeatureWorld>(
        &self,
        level: &mut L,
        random: &mut FeatureRandom,
        mut pos: [i32; 3],
        in_biome: InBiome<'_, L>,
    ) -> bool {
        let bounds = level.bounds();
        // The chance is drawn only for a block that could be replaced.
        while bounds.contains(pos[1])
            && self.replaceable.test(level, pos)
            && random.next_f32() < self.chance
        {
            level.set_block(pos[0], pos[1], pos[2], self.block);
            pos = std::array::from_fn(|axis| pos[axis] + self.step[axis]);
        }
        if let Some(cap) = &self.cap {
            // Even a pillar with no blocks is capped, one step back from
            // where it would have begun.
            let last = std::array::from_fn(|axis| pos[axis] - self.step[axis]);
            cap.place(level, random, last, in_biome);
        }
        true
    }
}

/// A ragged square of blocks dropped onto the ground under it. Columns
/// away from both of its axes are the likeliest to be left out.
#[derive(Debug)]
pub struct PatchySquare {
    block: StateProvider,
    /// What a block falls through on its way to the ground.
    through: BlockPredicate,
    /// How far a block may fall.
    drop: i32,
    size: i32,
}

impl PatchySquare {
    pub fn parse(json: &Value, registries: &Registries<'_>) -> Self {
        let int = |key: &str| {
            json[key]
                .as_i64()
                .unwrap_or_else(|| panic!("{key} in {json}")) as i32
        };
        Self {
            block: registries.provider(&json["block"]),
            through: BlockPredicate::parse(&json["project_through"]),
            drop: int("max_projection_height"),
            size: int("size"),
        }
    }

    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
    ) -> bool {
        let area = self.size * self.size;
        let mut placed = false;
        for dx in -self.size..=self.size {
            for dz in -self.size..=self.size {
                if random.below(area + 1) + (dx * dz).abs() > area {
                    continue;
                }
                let [x, z] = [x + dx, z + dz];
                let landing = (y - self.drop..=y)
                    .rev()
                    .find(|&y| !self.through.test(level, [x, y - 1, z]));
                let Some(y) = landing else { continue };
                if let Some(state) = self.block.pick(level, random, [x, y, z]) {
                    level.set_block(x, y, z, state);
                    placed = true;
                }
            }
        }
        placed
    }
}
