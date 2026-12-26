//! End decoration, measured on layered terrain by the feature probe.

use glowberry_data::{BlockState, block, tags::block::SUPPORTS_CHORUS_PLANT};
use glowberry_nbt::{Compound, Tag};

use crate::{
    block::Direction,
    decoration::FeatureWorld,
    random::{Bits, CarverRandom, FeatureRandom, Random},
};

/// A small island with its top layer at `y`.
pub fn island<B: Bits>(
    level: &mut impl FeatureWorld,
    random: &mut Random<B>,
    [x, mut y, z]: [i32; 3],
) -> bool {
    // Measure the radius in half blocks. The outermost row of an integer
    // radius stops one short of the circle's four axis intercepts.
    let mut diameter = 2 * random.between(4, 6);
    while diameter > 1 {
        let extent = (diameter + 1) / 2;
        for dx in -extent..=extent {
            for dz in -extent..=extent {
                if 4 * (dx * dx + dz * dz) <= (diameter + 2).pow(2) {
                    level.set_block(x + dx, y, z + dz, block::END_STONE);
                }
            }
        }
        diameter -= 1 + 2 * random.below(2);
        y -= 1;
    }
    true
}

pub(crate) fn platform(level: &mut impl FeatureWorld, [x, y, z]: [i32; 3]) -> bool {
    for j in z - 2..=z + 2 {
        for i in x - 2..=x + 2 {
            level.set_block(i, y - 1, j, block::OBSIDIAN);
            for k in y..=y + 2 {
                level.set_block(i, k, j, block::AIR);
            }
        }
    }
    true
}

/// The exit fountain is a separate feature from the biome's arrival platform.
/// Emit the finished blocks so live placement can use normal block updates.
pub fn podium([x, y, z]: [i32; 3], active: bool, mut place: impl FnMut([i32; 3], BlockState)) {
    for dz in -3i32..=3 {
        for h in -1i32..=3 {
            for dx in -3i32..=3 {
                let r2 = dx * dx + dz * dz;
                if r2 + h.max(0).pow(2) > 12 {
                    continue;
                }
                let state = if h < 0 {
                    if r2 <= 6 {
                        block::BEDROCK
                    } else {
                        block::END_STONE
                    }
                } else if h == 0 && r2 > 6 {
                    block::BEDROCK
                } else if h == 0 && active {
                    block::END_PORTAL
                } else {
                    block::AIR
                };
                place([x + dx, y + h, z + dz], state);
            }
        }
    }
    for h in 0..=3 {
        place([x, y + h, z], block::BEDROCK);
    }
    for dir in Direction::HORIZONTAL {
        let [dx, _, dz] = dir.offset();
        place(
            [x + dx, y + 2, z + dz],
            block::WALL_TORCH.with_str("facing", dir.name()).unwrap(),
        );
    }
}

/// A gateway's shell and the block in it. It leads nowhere yet without an
/// `exit`.
pub fn gateway(
    level: &mut impl FeatureWorld,
    [x, y, z]: [i32; 3],
    exit: Option<[i32; 3]>,
    exact: bool,
) -> bool {
    for dx in -1i32..=1 {
        for dz in -1i32..=1 {
            let radius = dx.abs() + dz.abs();
            for dy in -2i32..=2 {
                let state = match (dy.abs(), radius) {
                    (0, 0) => block::END_GATEWAY,
                    (1, 0..=1) | (2, 0) => block::BEDROCK,
                    _ => block::AIR,
                };
                level.set_block(x + dx, y + dy, z + dz, state);
            }
        }
    }
    let mut tag = Compound::new().with("Age", 0i64);
    if let Some(exit) = exit {
        tag.insert("exit_portal", Tag::int_array(exit.to_vec()));
    }
    if exact {
        tag.insert("ExactTeleport", true);
    }
    level.set_block_entity([x, y, z], "minecraft:end_gateway", tag);
    true
}

// The ten centres on the radius 42 circle, in shuffle order. The west
// centre falls just north of the chunk boundary.
const RING: [[i32; 2]; 10] = [
    [42, 0],
    [33, 24],
    [12, 39],
    [-13, 39],
    [-34, 24],
    [-42, -1],
    [-34, -25],
    [-13, -40],
    [12, -40],
    [33, -25],
];

/// One of the obsidian pillars round the island.
#[derive(Clone, Copy, Debug)]
pub struct Spike {
    pub x: i32,
    pub z: i32,
    pub radius: i32,
    /// The bedrock that holds its fire. The crystal stands one above.
    pub top: i32,
    caged: bool,
}

/// The pillars of a world, in the order a respawn rebuilds them.
pub fn ring(seed: i64) -> [Spike; 10] {
    let key = CarverRandom::new(seed).next_i64() & 0xffff;
    let mut shuffle = CarverRandom::new(key);
    let mut ranks = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
    for end in (1..ranks.len()).rev() {
        ranks.swap(end, shuffle.below(end as i32 + 1) as usize);
    }
    std::array::from_fn(|slot| Spike {
        x: RING[slot][0],
        z: RING[slot][1],
        radius: 2 + ranks[slot] / 3,
        top: 76 + 3 * ranks[slot],
        caged: matches!(ranks[slot], 1 | 2),
    })
}

pub(crate) fn spikes(
    level: &mut impl FeatureWorld,
    random: &mut FeatureRandom,
    [x, _, z]: [i32; 3],
) -> bool {
    let here = |&[i, j]: &[i32; 2]| (x >> 4, z >> 4) == (i >> 4, j >> 4);
    if let Some(slot) = RING.iter().position(here) {
        ring(level.seed())[slot].place(level, random);
    }
    true
}

impl Spike {
    /// Builds the pillar with its crystal, and its cage if it has one.
    pub fn place(&self, level: &mut impl FeatureWorld, random: &mut FeatureRandom) {
        let Self {
            x: cx,
            z: cz,
            radius,
            top,
            caged,
        } = *self;
        for dx in -radius..=radius {
            for dz in -radius..=radius {
                let (i, j) = (cx + dx, cz + dz);
                let solid = dx * dx + dz * dz <= radius * radius + 1;
                if solid {
                    for y in level.bounds().min_y..top {
                        level.set_block(i, y, j, block::OBSIDIAN);
                    }
                }
                for y in (if solid { top } else { 66 })..=top + 10 {
                    level.set_block(i, y, j, block::AIR);
                }
            }
        }
        if caged {
            cage(level, cx, top, cz);
        }
        level.spawn_crystal(
            [cx as f64 + 0.5, (top + 1) as f64, cz as f64 + 0.5],
            random.next_f32() * 360.0,
        );
        level.set_block(cx, top, cz, block::BEDROCK);
        level.set_block(cx, top + 1, cz, block::FIRE);
    }
}

fn cage(level: &mut impl FeatureWorld, x: i32, y: i32, z: i32) {
    for dy in 0..=3 {
        let has_bars = |i: i32, j: i32| {
            let edge = i.abs().max(j.abs());
            edge == 2 || (dy == 3 && edge < 2)
        };
        for dx in -2..=2 {
            for dz in -2..=2 {
                if !has_bars(dx, dz) {
                    continue;
                }
                let mut bars = block::IRON_BARS;
                for dir in Direction::HORIZONTAL {
                    let [i, _, j] = dir.offset();
                    if has_bars(dx + i, dz + j) {
                        bars = bars.with_str(dir.name(), "true").unwrap();
                    }
                }
                level.set_block(x + dx, y + dy, z + dz, bars);
            }
        }
    }
}

pub(crate) fn chorus(
    level: &mut impl FeatureWorld,
    random: &mut FeatureRandom,
    [x, y, z]: [i32; 3],
) -> bool {
    if !level.block(x, y, z).data().is_air()
        || !SUPPORTS_CHORUS_PLANT.contains(level.block(x, y - 1, z).block().0)
    {
        return false;
    }
    stem(level, x, y, z);
    branch(level, random, [x, z], [x, y, z], 0);
    true
}

fn stem(level: &mut impl FeatureWorld, x: i32, y: i32, z: i32) {
    let mut plant = block::CHORUS_PLANT;
    for dir in Direction::ALL {
        let [dx, dy, dz] = dir.offset();
        let next = level.block(x + dx, y + dy, z + dz).block();
        if next == block::CHORUS_PLANT.block()
            || next == block::CHORUS_FLOWER.block()
            || (dy == -1 && SUPPORTS_CHORUS_PLANT.contains(next.0))
        {
            plant = plant.with_str(dir.name(), "true").unwrap();
        }
    }
    level.set_block(x, y, z, plant);
}

fn clear_sides(
    level: &impl FeatureWorld,
    x: i32,
    y: i32,
    z: i32,
    parent: Option<Direction>,
) -> bool {
    Direction::HORIZONTAL.into_iter().all(|dir| {
        let [dx, _, dz] = dir.offset();
        Some(dir) == parent || level.block(x + dx, y, z + dz).data().is_air()
    })
}

/// Children spend their draws before the next sibling is chosen. Only a
/// completed stem without a successful fork gets a flower.
fn branch(
    level: &mut impl FeatureWorld,
    random: &mut FeatureRandom,
    root: [i32; 2],
    [x, y, z]: [i32; 3],
    depth: u8,
) {
    let trunk = i32::from(depth == 0);
    let top = y + 1 + trunk + random.below(4);
    for h in y + 1..=top {
        if !clear_sides(level, x, h, z, None) {
            return;
        }
        stem(level, x, h, z);
        stem(level, x, h - 1, z);
    }
    let mut forked = false;
    if depth < 4 {
        for _ in 0..random.below(4) + trunk {
            let dir = Direction::HORIZONTAL[random.below(4) as usize];
            let [dx, _, dz] = dir.offset();
            let (i, j) = (x + dx, z + dz);
            if (i - root[0]).abs().max((j - root[1]).abs()) < 8
                && level.block(i, top, j).data().is_air()
                && level.block(i, top - 1, j).data().is_air()
                && clear_sides(level, i, top, j, Some(dir.opposite()))
            {
                forked = true;
                stem(level, i, top, j);
                stem(level, x, top, z);
                branch(level, random, root, [i, top, j], depth + 1);
            }
        }
    }
    if !forked {
        level.set_block(
            x,
            top,
            z,
            block::CHORUS_FLOWER.with_str("age", "5").unwrap(),
        );
    }
}
