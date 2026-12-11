use super::{Attachment, Growth, HORIZONTAL, Tree, layer, replaceable};
use crate::block::Blocks;
use crate::{decoration::FeatureWorld, random::FeatureRandom, trig, value::IntProvider};
use glowberry_data::BlockState;
use serde_json::Value;

#[derive(Debug)]
pub(super) enum ExtraTrunk {
    Fork,
    Poplar {
        branches: IntProvider,
        clear_top: i32,
    },
    Cherry {
        count: IntProvider,
        length: IntProvider,
        start: [i32; 2],
        end: IntProvider,
    },
    Giant {
        jungle: bool,
    },
    Bending {
        bend: IntProvider,
        min_leaves: i32,
    },
    Upwards {
        through: Blocks,
        length: IntProvider,
        steps: IntProvider,
        chance: f32,
    },
}

impl ExtraTrunk {
    pub(super) fn parse(kind: &str, json: &Value) -> Option<Self> {
        Some(match kind {
            "minecraft:forking_trunk_placer" => Self::Fork,
            "minecraft:poplar_trunk_placer" => Self::Poplar {
                branches: IntProvider::parse(&json["branch_amount"]),
                clear_top: json["trunk_height_above_branches"]
                    .as_i64()
                    .expect("poplar trunk top") as i32,
            },
            "minecraft:cherry_trunk_placer" => Self::Cherry {
                count: IntProvider::parse(&json["branch_count"]),
                length: IntProvider::parse(&json["branch_horizontal_length"]),
                start: ["min_inclusive", "max_inclusive"].map(|key| {
                    json["branch_start_offset_from_top"][key]
                        .as_i64()
                        .expect("branch start") as i32
                }),
                end: IntProvider::parse(&json["branch_end_offset_from_top"]),
            },
            "minecraft:giant_trunk_placer" => Self::Giant { jungle: false },
            "minecraft:mega_jungle_trunk_placer" => Self::Giant { jungle: true },
            "minecraft:bending_trunk_placer" => Self::Bending {
                bend: IntProvider::parse(&json["bend_length"]),
                min_leaves: json["min_height_for_leaves"].as_i64().unwrap_or(1) as i32,
            },
            "minecraft:upwards_branching_trunk_placer" => Self::Upwards {
                through: Blocks::parse(&json["can_grow_through"]),
                length: IntProvider::parse(&json["extra_branch_length"]),
                steps: IntProvider::parse(&json["extra_branch_steps"]),
                chance: json["place_branch_per_log_probability"]
                    .as_f64()
                    .expect("branch chance") as f32,
            },
            _ => return None,
        })
    }

    pub(super) fn can_grow_through(&self, state: BlockState) -> bool {
        matches!(self, Self::Upwards { through, .. } if through.contains(state))
    }

    pub(super) fn place(
        &self,
        growth: &mut Growth<'_, impl FeatureWorld>,
        random: &mut FeatureRandom,
        [x, y, z]: [i32; 3],
        height: i32,
        tree: &Tree,
    ) -> Vec<Attachment> {
        match self {
            Self::Fork => {
                growth.soil(random, tree, [x, y - 1, z]);
                let direction = random.below(4) as usize;
                let [dx, dz] = HORIZONTAL[direction];
                let bend_start = height - random.below(4) - 1;
                let mut bend_steps = 3 - random.below(3);
                let (mut tx, mut tz) = (x, z);
                let mut last = None;
                for dy in 0..height {
                    if dy >= bend_start && bend_steps > 0 {
                        tx += dx;
                        tz += dz;
                        bend_steps -= 1;
                    }
                    if growth.log(random, tree, [tx, y + dy, tz], None) {
                        last = Some([tx, y + dy + 1, tz]);
                    }
                }
                let mut attachments: Vec<_> = last.into_iter().map(crown).collect();
                let fork = random.below(4) as usize;
                if fork != direction {
                    let [dx, dz] = HORIZONTAL[fork];
                    let start = bend_start - random.below(2) - 1;
                    let steps = 1 + random.below(3);
                    let (mut tx, mut tz) = (x, z);
                    let mut last = None;
                    for dy in start..(start + steps).min(height) {
                        if dy < 1 {
                            continue;
                        }
                        tx += dx;
                        tz += dz;
                        if growth.log(random, tree, [tx, y + dy, tz], None) {
                            last = Some([tx, y + dy + 1, tz]);
                        }
                    }
                    if let Some(pos) = last {
                        attachments.push(Attachment {
                            radius_offset: -1,
                            ..crown(pos)
                        });
                    }
                }
                attachments
            }
            Self::Giant { jungle } => {
                let square = [[0, 0], [1, 0], [1, 1], [0, 1]];
                for [dx, dz] in [[0, 0], [1, 0], [0, 1], [1, 1]] {
                    growth.soil(random, tree, [x + dx, y - 1, z + dz]);
                }
                for dy in 0..height {
                    for [dx, dz] in square {
                        if dy < height - 1 || (dx == 0 && dz == 0) {
                            growth.log(random, tree, [x + dx, y + dy, z + dz], None);
                        }
                    }
                }
                let mut attachments = vec![Attachment {
                    double: true,
                    ..crown([x, y + height, z])
                }];
                if *jungle {
                    let mut dy = height - 2 - random.below(4);
                    while dy > height / 2 {
                        let angle = f64::from(random.next_f32() * std::f32::consts::TAU);
                        let [cos, sin] = [trig::cos(angle), trig::sin(angle)];
                        let mut tip = [x, y + dy, z];
                        for step in 0..5 {
                            tip[0] = x + (1.5 + cos * step as f32) as i32;
                            tip[2] = z + (1.5 + sin * step as f32) as i32;
                            growth.log(random, tree, [tip[0], y + dy - 3 + step / 2, tip[2]], None);
                        }
                        attachments.push(Attachment {
                            radius_offset: -2,
                            ..crown(tip)
                        });
                        dy -= 2 + random.below(4);
                    }
                }
                attachments
            }
            Self::Poplar {
                branches,
                clear_top,
            } => {
                use crate::block::Direction;
                growth.soil(random, tree, [x, y - 1, z]);
                for dy in 0..height {
                    growth.log(random, tree, [x, y + dy, z], None);
                    let mut directions = Direction::ALL;
                    super::java_shuffle(&mut directions, random);
                    if dy == height - clear_top - 1 {
                        let count = branches.sample(random) as usize;
                        for side in directions
                            .into_iter()
                            .filter(|side| !matches!(side, Direction::Up | Direction::Down))
                            .take(count)
                        {
                            let [dx, _, dz] = side.offset();
                            growth.log(
                                random,
                                tree,
                                [x + dx, y + dy, z + dz],
                                Some(if dx == 0 { "z" } else { "x" }),
                            );
                        }
                    }
                }
                vec![crown([x, y + height, z])]
            }
            Self::Cherry {
                count,
                length,
                start: [min, max],
                end,
            } => {
                growth.soil(random, tree, [x, y - 1, z]);
                let first = random.between(*min, *max);
                let other = random.between(*min, max - 1);
                let starts = [first, other + i32::from(other >= first)]
                    .map(|offset| (height - 1 + offset).max(0));
                let count = count.sample(random);
                let central = count == 3;
                let trunk = if central {
                    height
                } else if count == 2 {
                    1 + starts[0].max(starts[1])
                } else {
                    1 + starts[0]
                };
                for dy in 0..trunk {
                    growth.log(random, tree, [x, y + dy, z], None);
                }
                let mut attachments = Vec::new();
                if central {
                    attachments.push(crown([x, y + height, z]));
                }
                let direction = random.below(4) as usize;
                for (i, start) in starts.into_iter().take(count.min(2) as usize).enumerate() {
                    let [dx, dz] = HORIZONTAL[(direction + 2 * i) % 4];
                    let axis = if dx == 0 { "z" } else { "x" };
                    let end = height - 1 + end.sample(random);
                    let extra = central || start < trunk - 1 || end < start;
                    let length = length.sample(random) + i32::from(extra);
                    let mut pos = [x, y + start, z];
                    let target = [x + length * dx, y + end, z + length * dz];
                    for _ in 0..1 + i32::from(extra) {
                        pos[0] += dx;
                        pos[2] += dz;
                        growth.log(random, tree, pos, Some(axis));
                    }
                    while pos != target {
                        let vertical = (pos[1] - target[1]).abs();
                        let horizontal = (pos[0] - target[0]).abs() + (pos[2] - target[2]).abs();
                        let rise =
                            random.next_f32() < vertical as f32 / (vertical + horizontal) as f32;
                        if rise {
                            pos[1] += (target[1] - pos[1]).signum();
                        } else {
                            pos[0] += dx;
                            pos[2] += dz;
                        }
                        growth.log(random, tree, pos, Some(if rise { "y" } else { axis }));
                    }
                    attachments.push(crown([pos[0], pos[1] + 1, pos[2]]));
                }
                attachments
            }
            Self::Upwards {
                length,
                steps,
                chance,
                ..
            } => {
                let mut attachments = Vec::new();
                for dy in 0..height {
                    if growth.log(random, tree, [x, y + dy, z], None)
                        && dy < height - 1
                        && random.next_f32() < *chance
                    {
                        let [dx, dz] = HORIZONTAL[random.below(4) as usize];
                        let drop = (length.sample(random) - length.sample(random) - 1).max(0);
                        let steps = steps.sample(random).min(height);
                        let mut tip = [x, y + dy, z];
                        for step in 1..steps {
                            tip = [tip[0] + dx, y + dy + step - drop, tip[2] + dz];
                            if growth.log(random, tree, tip, None) {
                                attachments.push(crown(tip));
                            }
                        }
                        if tip[1] > y + dy {
                            attachments.push(crown([tip[0], tip[1] + 1, tip[2]]));
                            attachments.push(crown([tip[0], tip[1] - 1, tip[2]]));
                        }
                    }
                }
                attachments.push(crown([x, y + height, z]));
                attachments
            }
            Self::Bending { bend, min_leaves } => {
                let [dx, dz] = HORIZONTAL[random.below(4) as usize];
                growth.soil(random, tree, [x, y - 1, z]);
                let mut pos = [x, y, z];
                let mut attachments = Vec::new();
                let last = height - 1;
                for dy in 0..=last {
                    if dy + 1 >= last + random.below(2) {
                        pos[0] += dx;
                        pos[2] += dz;
                    }
                    if replaceable(growth.get(pos)) {
                        growth.log(random, tree, pos, None);
                    }
                    if dy >= *min_leaves {
                        attachments.push(crown(pos));
                    }
                    pos[1] += 1;
                }
                for _ in 0..=bend.sample(random) {
                    if replaceable(growth.get(pos)) {
                        growth.log(random, tree, pos, None);
                    }
                    attachments.push(crown(pos));
                    pos[0] += dx;
                    pos[2] += dz;
                }
                attachments
            }
        }
    }
}

fn crown(pos: [i32; 3]) -> Attachment {
    Attachment {
        pos,
        radius_offset: 0,
        double: false,
    }
}

#[derive(Debug)]
pub(super) enum ExtraFoliage {
    Acacia,
    Poplar {
        height: IntProvider,
        hole: f32,
    },
    Bush(i32),
    Jungle(i32),
    MegaPine(IntProvider),
    Cherry {
        height: IntProvider,
        corner: f32,
        bottom: f32,
        hanging: f32,
        extension: f32,
    },
    Spread {
        height: IntProvider,
        attempts: i32,
    },
}

impl ExtraFoliage {
    pub(super) fn parse(kind: &str, json: &Value) -> Option<Self> {
        let height = || json["height"].as_i64().expect("foliage height") as i32;
        Some(match kind {
            "minecraft:acacia_foliage_placer" => Self::Acacia,
            "minecraft:poplar_foliage_placer" => Self::Poplar {
                height: IntProvider::parse(&json["height"]),
                hole: json["side_hole_chance"]
                    .as_f64()
                    .expect("poplar hole chance") as f32,
            },
            "minecraft:bush_foliage_placer" => Self::Bush(height()),
            "minecraft:jungle_foliage_placer" => Self::Jungle(height()),
            "minecraft:mega_pine_foliage_placer" => {
                Self::MegaPine(IntProvider::parse(&json["crown_height"]))
            }
            "minecraft:cherry_foliage_placer" => {
                let chance = |key: &str| json[key].as_f64().expect("cherry foliage chance") as f32;
                Self::Cherry {
                    height: IntProvider::parse(&json["height"]),
                    corner: chance("corner_hole_chance"),
                    bottom: chance("wide_bottom_layer_hole_chance"),
                    hanging: chance("hanging_leaves_chance"),
                    extension: chance("hanging_leaves_extension_chance"),
                }
            }
            "minecraft:random_spread_foliage_placer" => Self::Spread {
                height: IntProvider::parse(&json["foliage_height"]),
                attempts: json["leaf_placement_attempts"]
                    .as_i64()
                    .expect("leaf attempts") as i32,
            },
            _ => return None,
        })
    }

    pub(super) fn height(&self, random: &mut FeatureRandom) -> i32 {
        match self {
            Self::Acacia => 0,
            Self::Bush(height) | Self::Jungle(height) => *height,
            Self::MegaPine(height)
            | Self::Poplar { height, .. }
            | Self::Cherry { height, .. }
            | Self::Spread { height, .. } => height.sample(random),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the sampled dimensions belong to each attachment"
    )]
    pub(super) fn place(
        &self,
        growth: &mut Growth<'_, impl FeatureWorld>,
        random: &mut FeatureRandom,
        tree: &Tree,
        at: &Attachment,
        height: i32,
        radius: i32,
        offset: i32,
    ) {
        let r = radius + at.radius_offset;
        match self {
            Self::Poplar { hole, .. } => {
                let diagonal = if random.next_bool() { 1 } else { -1 };
                for i in 0..=height {
                    if i == height - 1 && radius >= 6 {
                        let [x, y, z] = at.pos;
                        let reach = radius - 5;
                        let y = y + offset + height - 8;
                        for d in -reach..=reach {
                            if d == 0 {
                                for dz in -reach..=reach {
                                    growth.foliage_log(random, tree, [x, y, z + dz], Some("z"));
                                }
                            } else {
                                growth.foliage_log(random, tree, [x + d, y, z], Some("x"));
                            }
                        }
                    }
                    let r = if i == height {
                        2
                    } else {
                        radius - (4 - i).max(i + 3 - height)
                    };
                    let long_edge = r + if i < 2 { 2 } else { 1 };
                    layer(
                        growth,
                        random,
                        tree,
                        at,
                        r,
                        offset + height - 5 - i,
                        |random, [dx, dz], _, r| {
                            let hole = random.next_f32() < *hole;
                            let across = (dx - diagonal * dz).abs();
                            let along = (dx + diagonal * dz).abs();
                            across > r
                                || along > long_edge
                                || hole && (across == r || along == long_edge)
                        },
                    );
                }
            }
            Self::Acacia => {
                layer(
                    growth,
                    random,
                    tree,
                    at,
                    r + 1,
                    offset - 1,
                    |_, _, [dx, dz], r| dx == r && dz == r,
                );
                layer(growth, random, tree, at, 1, offset, |_, _, _, _| false);
                layer(growth, random, tree, at, r, offset, |_, _, [dx, dz], _| {
                    dx > 0 && dz > 0
                });
            }
            Self::Bush(_) => {
                for dy in (offset - height..=offset).rev() {
                    let r = r - 1 - dy;
                    layer(growth, random, tree, at, r, dy, |random, _, [dx, dz], r| {
                        dx == r && dz == r && random.below(2) == 0
                    });
                }
            }
            Self::Jungle(_) => {
                let height = if at.double {
                    height
                } else {
                    1 + random.below(2)
                };
                for dy in (offset - height..=offset).rev() {
                    let r = r + 1 - dy;
                    layer(growth, random, tree, at, r, dy, |_, _, [dx, dz], r| {
                        dx + dz >= 7 || dx * dx + dz * dz > r * r
                    });
                }
            }
            Self::MegaPine(_) => {
                let mut last = 0;
                for dy in offset - height..=offset {
                    let depth = offset - dy;
                    let ring = r + (3.5 * depth as f32 / height as f32) as i32;
                    let ring_radius =
                        ring + i32::from(depth > 0 && ring == last && (at.pos[1] + dy) % 2 == 0);
                    layer(
                        growth,
                        random,
                        tree,
                        at,
                        ring_radius,
                        dy,
                        |_, _, [dx, dz], r| dx + dz >= 7 || dx * dx + dz * dz > r * r,
                    );
                    last = ring;
                }
            }
            Self::Cherry {
                corner,
                bottom,
                hanging,
                extension,
                ..
            } => {
                let r = r - 1;
                let row = |growth: &mut Growth<'_, _>, random: &mut FeatureRandom, r, dy, lower| {
                    layer(
                        growth,
                        random,
                        tree,
                        at,
                        r,
                        dy + offset,
                        |random, _, [dx, dz], r| {
                            if lower && (dx == r || dz == r) && random.next_f32() < *bottom {
                                return true;
                            }
                            if dx == r && dz == r {
                                return r > 2 || random.next_f32() < *corner;
                            }
                            r > 2 && dx + dz > r * 2 - 2 && random.next_f32() < *corner
                        },
                    );
                };
                row(growth, random, r - 2, height - 3, false);
                row(growth, random, r - 1, height - 4, false);
                for dy in (0..=height - 5).rev() {
                    row(growth, random, r, dy, false);
                }
                for (r, dy) in [(r, -1), (r - 1, -2)] {
                    row(growth, random, r, dy, dy == -1);
                    hanging_leaves(
                        growth,
                        random,
                        tree,
                        at,
                        r,
                        dy + offset,
                        [*hanging, *extension],
                    );
                }
            }
            Self::Spread { attempts, .. } => {
                if radius == 0 || height == 0 {
                    return;
                }
                for _ in 0..*attempts {
                    let x = random.below(radius) - random.below(radius);
                    let y = random.below(height) - random.below(height);
                    let z = random.below(radius) - random.below(radius);
                    growth.leaf(
                        random,
                        tree,
                        [at.pos[0] + x, at.pos[1] + offset + y, at.pos[2] + z],
                    );
                }
            }
        }
    }
}

fn hanging_leaves(
    growth: &mut Growth<'_, impl FeatureWorld>,
    random: &mut FeatureRandom,
    tree: &Tree,
    at: &Attachment,
    r: i32,
    dy: i32,
    [chance, extension]: [f32; 2],
) {
    let [x, y, z] = at.pos;
    // Follow the rim from the eastern edge. Each corner belongs to one side.
    for [dx, dz] in HORIZONTAL {
        for side in -r..r {
            let parent = [x - r * dz + side * dx, y + dy, z + r * dx + side * dz];
            if !growth.leaves.contains(parent) {
                continue;
            }
            let [px, py, pz] = parent;
            let below = [px, py - 1, pz];
            let extension_pos = [px, py - 2, pz];
            let in_reach =
                |pos: [i32; 3]| (0..3).map(|i| (pos[i] - at.pos[i]).abs()).sum::<i32>() <= 7;
            if in_reach(below)
                && random.next_f32() < chance
                && growth.leaf(random, tree, below)
                && in_reach(extension_pos)
                && random.next_f32() < extension
            {
                growth.leaf(random, tree, extension_pos);
            }
        }
    }
}
