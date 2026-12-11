//! Icebergs: a mound of ice afloat at sea level, round or oval, with a keel
//! tapering under the water and sometimes a notch cut out of one side.
//!
//! Worked out from `tools/feature-probe place` traces: a model of the
//! feature was fitted until it made vanilla's draws, reads and writes in
//! vanilla's order on every `places/iceberg.txt` experiment. Blocks on the
//! rim are decided by single-precision arithmetic and by integer division
//! that rounds towards zero, so both are deliberate here.

use std::f64::consts::{FRAC_PI_2, TAU};

use glowberry_data::{
    BlockState,
    block::{AIR, BLUE_ICE, ICE, PACKED_ICE, SNOW, SNOW_BLOCK, WATER},
};
use serde_json::Value;

use crate::{block, decoration::FeatureWorld, random::FeatureRandom};

/// How far a round iceberg's footprint is searched from its middle, and the
/// most an oval one's half length can be.
const REACH: i32 = 11;
/// The deepest a keel goes: it stops one layer short of this.
const MAX_DRAUGHT: i32 = 18;

#[derive(Debug)]
pub struct Iceberg {
    ice: BlockState,
}

impl Iceberg {
    pub fn parse(json: &Value) -> Self {
        Self {
            ice: block::state(&json["state"]),
        }
    }

    /// Always at sea level, whatever height it is asked for.
    pub fn place(
        &self,
        level: &mut impl FeatureWorld,
        random: &mut FeatureRandom,
        [x, _, z]: [i32; 3],
    ) -> bool {
        let centre = [x, level.sea_level(), z];
        let plan = Plan::draw(random);
        Build {
            level,
            random,
            centre,
            ice: self.ice,
            plan,
        }
        .run();
        true
    }
}

/// What an iceberg settles about itself before it places anything.
#[derive(Clone, Copy)]
struct Plan {
    /// Whether its upper layers are snow.
    snowy: bool,
    /// How far an oval is turned, in radians.
    turn: f64,
    /// An oval's half length and half width at the waterline.
    axes: [i32; 2],
    oval: bool,
    /// Layers from the waterline up.
    height: i32,
    /// How far below the waterline the keel is measured to.
    draught: i32,
    /// What its radius at each layer is scaled from.
    girth: i32,
}

impl Plan {
    fn draw(random: &mut FeatureRandom) -> Self {
        let snowy = random.next_f64() > 0.7;
        let turn = random.next_f64() * TAU;
        let axes = [REACH - random.below(5), 3 + random.below(3)];
        let oval = random.next_f64() > 0.7;
        let mut height = if oval {
            random.below(6) + 6
        } else {
            random.below(15) + 3
        };
        // One round iceberg in ten is a spire.
        if !oval && random.next_f64() > 0.9 {
            height += random.below(19) + 7;
        }
        let draught = (height + random.below(11)).min(MAX_DRAUGHT);
        let girth = (height + random.below(7) - random.below(5)).min(REACH);
        Self {
            snowy,
            turn,
            axes,
            oval,
            height,
            draught,
            girth,
        }
    }
}

/// The blocks an iceberg is made of, its own or another's.
fn is_berg(state: BlockState) -> bool {
    matches!(state, PACKED_ICE | BLUE_ICE | SNOW_BLOCK)
}

/// Half of a scaled girth, rounded up.
fn half(scale: f32) -> i32 {
    (scale / 2.0).ceil() as i32
}

/// An oval iceberg's radius `rise` layers above the waterline.
fn oval_radius(rise: i32, height: i32, girth: i32) -> i32 {
    half((1.0 - (rise * rise) as f32 / (height as f32 * 3.7)) * girth as f32)
}

/// How far a point lies outside an oval with these half axes, turned by
/// `turn`: negative inside, and never so where an axis is nothing.
fn oval_distance([dx, dz]: [i32; 2], [long, short]: [i32; 2], turn: f64) -> f64 {
    let (dx, dz) = (f64::from(dx), f64::from(dz));
    let (sin, cos) = (turn.sin(), turn.cos());
    let along = (dx * cos - dz * sin) / f64::from(long);
    let across = (dx * sin + dz * cos) / f64::from(short);
    along * along + across * across - 1.0
}

struct Build<'a, L> {
    level: &'a mut L,
    random: &'a mut FeatureRandom,
    centre: [i32; 3],
    ice: BlockState,
    plan: Plan,
}

impl<L: FeatureWorld> Build<'_, L> {
    fn run(&mut self) {
        let Plan {
            oval,
            height,
            draught,
            girth,
            axes: [long, _],
            ..
        } = self.plan;
        let reach = if oval { long } else { REACH };
        for dx in -reach..reach {
            for dz in -reach..reach {
                for rise in 0..height {
                    let radius = if oval {
                        oval_radius(rise, height, girth)
                    } else {
                        self.round_radius(rise, height, girth)
                    };
                    // The offset itself is compared, not its size, so the
                    // radius only ever cuts a round iceberg's east side.
                    if oval || dx < radius {
                        self.fill([dx, rise, dz], radius, reach, height);
                    }
                }
            }
        }
        self.trim();
        for dx in -reach..reach {
            for dz in -reach..reach {
                for depth in 1..draught {
                    // An oval keel shortens with depth, down to nothing.
                    let long = if oval {
                        let left = 1.0 - (depth * depth) as f32 / (draught as f32 * 8.0);
                        (long as f32 * left).ceil() as i32
                    } else {
                        reach
                    };
                    let radius = self.keel_radius(depth, draught, girth);
                    if dx < radius {
                        self.fill([dx, -depth, dz], radius, long, draught);
                    }
                }
            }
        }
        let notched = self.random.next_f64() > if oval { 0.1 } else { 0.7 };
        if notched {
            self.notch();
        }
    }

    /// A round iceberg's radius `rise` layers above the waterline: a dome,
    /// or a cone with a wide foot when it is tall.
    fn round_radius(&mut self, rise: i32, height: i32, girth: i32) -> i32 {
        let slope = 3.5 - self.random.next_f32();
        let mut scale = (1.0 - (rise * rise) as f32 / (height as f32 * slope)) * girth as f32;
        if height > 15 + self.random.below(5) {
            let rise = if rise < 3 + self.random.below(6) {
                rise / 2
            } else {
                rise
            };
            scale = (1.0 - rise as f32 / (height as f32 * slope * 0.4)) * girth as f32;
        }
        half(scale)
    }

    /// The radius `depth` layers down a keel `draught` deep.
    fn keel_radius(&mut self, depth: i32, draught: i32, girth: i32) -> i32 {
        let slope = 1.0 + self.random.next_f32() / 2.0;
        half((1.0 - depth as f32 / (draught as f32 * slope)) * girth as f32)
    }

    /// Lays the block at an offset from the centre if it is inside the
    /// layer's outline, which is `tall` layers from the waterline to its tip.
    fn fill(&mut self, [dx, dy, dz]: [i32; 3], radius: i32, long: i32, tall: i32) {
        let Plan {
            oval, turn, axes, ..
        } = self.plan;
        let from_tip = tall - dy;
        let distance = if oval {
            // Its top three layers each lose a block of width.
            let short = if dy > 0 && from_tip <= 3 {
                axes[1] - (4 - from_tip)
            } else {
                axes[1]
            };
            oval_distance([dx, dz], [long, short], turn)
        } else {
            // A circle with a ragged edge. No radius gives no circle.
            let ragged = 10.0 * self.random.next_f32().clamp(0.2, 0.8) / radius as f32;
            f64::from(ragged) + f64::from(dx * dx + dz * dz - radius * radius)
        };
        if distance < 0.0 {
            let rim = if oval {
                -0.5
            } else {
                f64::from(-6 - self.random.below(3))
            };
            // One block in ten near the rim is left out.
            if distance > rim && self.random.next_f64() > 0.9 {
                return;
            }
            self.lay([dx, dy, dz], from_tip, tall);
        }
    }

    /// Ice, or snow near the top of a snowy iceberg, where the world has
    /// air, water, ice or snow.
    fn lay(&mut self, offset: [i32; 3], from_tip: i32, tall: i32) {
        let [x, y, z] = self.at(offset);
        let old = self.level.block(x, y, z);
        let water = old.block() == WATER.block();
        if !(old.data().is_air() || water || matches!(old, SNOW_BLOCK | ICE)) {
            return;
        }
        let Plan { oval, snowy, .. } = self.plan;
        // An oval iceberg has bare patches in its snow.
        let covered = !oval || self.random.next_f64() > 0.05;
        let spread = (tall / if oval { 3 } else { 2 }).max(1);
        let snow = snowy
            && !water
            && f64::from(from_tip) <= f64::from(self.random.below(spread)) + f64::from(tall) * 0.6
            && covered;
        self.level
            .set_block(x, y, z, if snow { SNOW_BLOCK } else { self.ice });
    }

    /// Clears what the layers above water left hanging: blocks over air go
    /// along with the block above them, and ice or snow with fewer than two
    /// of its kind beside it goes too.
    fn trim(&mut self) {
        let Plan {
            oval,
            height,
            girth,
            axes: [long, _],
            ..
        } = self.plan;
        let reach = if oval { long } else { girth / 2 };
        for dx in -reach..=reach {
            for dz in -reach..=reach {
                for rise in 0..=height {
                    let [x, y, z] = self.at([dx, rise, dz]);
                    let state = self.level.block(x, y, z);
                    if !is_berg(state) && state.block() != SNOW.block() {
                        continue;
                    }
                    if self.level.block(x, y - 1, z).data().is_air() {
                        self.level.set_block(x, y, z, AIR);
                        self.level.set_block(x, y + 1, z, AIR);
                    } else if is_berg(state) {
                        let bare = [[-1, 0], [1, 0], [0, -1], [0, 1]]
                            .into_iter()
                            .filter(|[dx, dz]| !is_berg(self.level.block(x + dx, y, z + dz)))
                            .count();
                        if bare >= 3 {
                            self.level.set_block(x, y, z, AIR);
                        }
                    }
                }
            }
        }
    }

    /// Cuts a slot out of the iceberg, off centre: air above the waterline
    /// and water below it.
    fn notch(&mut self) {
        let Plan {
            oval,
            turn,
            height,
            girth,
            axes,
            ..
        } = self.plan;
        let random = &mut *self.random;
        let mut sign = || if random.next_bool() { -1 } else { 1 };
        let signs = [sign(), sign()];
        // Close to the centre, or redrawn further out half the time.
        let mut offset = || {
            let near = random.below((girth / 2 - 2).max(1));
            if random.next_bool() {
                girth / 2 + 1 - random.below((girth - girth / 2 - 1).max(1))
            } else {
                near
            }
        };
        let mut offsets = [offset(), offset()];
        if oval {
            offsets = [random.below((axes[0] - 5).max(1)); 2];
        }
        let middle = [signs[0] * offsets[0], signs[1] * offsets[1]];
        // An oval is cut across its length, a round iceberg any way.
        let turn = if oval {
            turn + FRAC_PI_2
        } else {
            random.next_f64() * TAU
        };
        for rise in 0..height - 3 {
            let radius = self.round_radius(rise, height, girth);
            self.carve(radius, rise, middle, turn);
        }
        // How deep the slot goes is drawn afresh at every layer.
        let mut depth = 1;
        while -depth > -height + self.random.below(5) {
            let radius = self.keel_radius(depth, height, girth);
            self.carve(radius, -depth, middle, turn);
            depth += 1;
        }
    }

    /// One layer of the notch: an oval around `middle`.
    fn carve(&mut self, radius: i32, dy: i32, middle: [i32; 2], turn: f64) {
        let [long, short] = self.plan.axes;
        let reach = radius + 1 + long / 3;
        let across = (radius - 3).min(3) + short / 2 - 1;
        for dx in -reach..reach {
            for dz in -reach..reach {
                let offset = [dx - middle[0], dz - middle[1]];
                let inside = oval_distance(offset, [reach, across], turn) < 0.0;
                let [x, y, z] = self.at([dx, dy, dz]);
                if !inside || !is_berg(self.level.block(x, y, z)) {
                    continue;
                }
                if dy < 0 {
                    self.level.set_block(x, y, z, WATER);
                } else {
                    self.level.set_block(x, y, z, AIR);
                    // Snow a neighbouring chunk already laid on the ice.
                    if self.level.block(x, y + 1, z).block() == SNOW.block() {
                        self.level.set_block(x, y + 1, z, AIR);
                    }
                }
            }
        }
    }

    fn at(&self, [dx, dy, dz]: [i32; 3]) -> [i32; 3] {
        [
            self.centre[0] + dx,
            self.centre[1] + dy,
            self.centre[2] + dz,
        ]
    }
}
