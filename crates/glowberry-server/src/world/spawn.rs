//! Where a new world puts its spawn.
//!
//! The clean-room evidence comes from vanilla's spawn positions for known
//! seeds, its scores for synthetic climates and its chunk search on open
//! water. `tools/spawn-probe` drives vanilla as a black box.
//!
//! The search scores positions by how far their climate falls outside the
//! overworld's spawn targets, plus their squared distance from the origin,
//! and keeps the first lowest score. It tries rings around the origin, then
//! finer rings around the best of those. The spawn is then the first column
//! of that position's chunk that isn't under a fluid, trying chunks further
//! out in a spiral when there is none.
//!
//! Vanilla runs this on fully generated chunks. Glowberry searches before
//! decoration, so where vanilla stands on a tree Glowberry stands on the
//! ground below, and water that vanilla covers in ice or lily pads stays open.

use glowberry_data::{BlockState, spawns::overworld_spawn_targets};
use glowberry_terrain::{Generator, Scratch};

use super::{
    chunk::{Chunk, ChunkPos, LIGHT_HEIGHT},
    generation::{self, Quick, Staged, Terrain},
};

/// An interval of one climate parameter, as `[min, max]`.
type Interval = Option<[f32; 2]>;

/// How much a squared climate miss counts against a squared block distance.
/// One quantised step outside a target costs as much as 2,048 blocks.
const MISS_WEIGHT: i64 = 2048 * 2048;

/// The first search: rings 512 blocks apart out to 2,048 around the origin.
const COARSE: (f64, f64) = (512.0, 2048.0);
/// The second: rings 32 blocks apart out to 512 around the best so far.
const FINE: (f64, f64) = (32.0, 512.0);

/// The climate quantised the way biome parameters are.
fn quantise(value: f32) -> i64 {
    (value * 10000.0) as i64
}

/// The squared distance of a climate sample from the nearest target.
fn miss(targets: &[[Interval; 6]], climate: [i64; 6]) -> i64 {
    let miss_one = |target: &[Interval; 6]| -> i64 {
        target
            .iter()
            .zip(climate)
            .filter_map(|(interval, value)| {
                let [min, max] = interval.map(|range| range.map(quantise))?;
                let outside = (min - value).max(value - max).max(0);
                Some(outside * outside)
            })
            .sum()
    };
    targets
        .iter()
        .map(miss_one)
        .min()
        .expect("there are targets")
}

fn score(generator: &Generator, targets: &[[Interval; 6]], x: i32, z: i32) -> i64 {
    // The climate is sampled at the corner of the 4 by 4 cell, as biomes are.
    let climate = generator.climate(x & !3, 0, z & !3);
    let (x, z) = (i64::from(x), i64::from(z));
    MISS_WEIGHT * miss(targets, climate) + x * x + z * z
}

/// The position the climate search settles on, in blocks.
pub fn search(generator: &Generator) -> [i32; 2] {
    let targets = overworld_spawn_targets();
    let mut best = ([0, 0], score(generator, targets, 0, 0));
    for (step, radius) in [COARSE, FINE] {
        let centre = best.0;
        let mut ring = step;
        while ring <= radius {
            // Points one step apart along the ring, from +z turning towards +x.
            let mut angle = 0.0;
            while angle < std::f64::consts::TAU {
                let x = centre[0] + (ring * angle.sin()) as i32;
                let z = centre[1] + (ring * angle.cos()) as i32;
                let score = score(generator, targets, x, z);
                if score < best.1 {
                    best = ([x, z], score);
                }
                angle += step / ring;
            }
            ring += step;
        }
    }
    best.0
}

/// Chunks the spawn may move to, in the order tried: a square spiral out
/// from the search's chunk, east first, then south, west and north.
fn spiral() -> impl Iterator<Item = [i32; 2]> {
    // The spawn probe's surface scan reached chunk offsets -5 to 5 on both axes.
    const MAX_CHUNK_OFFSET: i32 = 5;
    const DIRECTIONS: [[i32; 2]; 4] = [[1, 0], [0, 1], [-1, 0], [0, -1]];
    let legs = (0..).flat_map(|leg: usize| {
        let length = leg / 2 + 1;
        std::iter::repeat_n(DIRECTIONS[leg % 4], length)
    });
    let steps = legs.scan([0, 0], |at, [dx, dz]| {
        *at = [at[0] + dx, at[1] + dz];
        Some(*at)
    });
    std::iter::once([0, 0])
        .chain(steps)
        .filter(|at| at.iter().all(|d| d.abs() <= MAX_CHUNK_OFFSET))
        .take(((2 * MAX_CHUNK_OFFSET + 1) * (2 * MAX_CHUNK_OFFSET + 1)) as usize)
}

/// The first column, x outermost, with something to stand on: the highest
/// block with a whole top face, as long as there is no fluid above it.
/// Returns chunk-local x and z and the y to stand at, which is above leaves.
fn column(chunk: &Chunk) -> Option<[i32; 3]> {
    const MOTION_BLOCKING: usize = 2;
    (0..16)
        .flat_map(|x| (0..16).map(move |z| (x, z)))
        .find_map(|(x, z)| {
            let ground = (chunk.min_y()..chunk.height(MOTION_BLOCKING, x, z))
                .rev()
                .map(|y| (y, chunk.block(x, y, z)))
                .find(|(_, state)| !state.data().fluid.is_empty() || has_whole_top(*state));
            let (y, _) = ground.filter(|(_, state)| state.data().fluid.is_empty())?;
            Some([x as i32, y + 1, z as i32])
        })
}

pub(super) fn has_whole_top(state: BlockState) -> bool {
    state
        .data()
        .collision
        .boxes()
        .iter()
        .any(|part| [part.min[0], part.min[2]] == [0.0; 2] && part.max == [1.0; 3])
}

/// Vanilla's spawn for a new world with this overworld.
pub fn of(terrain: &Terrain) -> [i32; 3] {
    match terrain {
        Terrain::Normal(overworld) => find(&overworld.generator),
        Terrain::Superflat(world) => find_surface([0, 0], world.flat.spawn_height(), |cx, cz| {
            // What grows on the layers can be the ground: a tree, or the
            // platform of the void.
            let mut region = std::array::from_fn(|i| {
                let i = i as i32;
                let pos = ChunkPos {
                    x: cx + i % 3 - 1,
                    z: cz + i / 3 - 1,
                };
                Some(Box::new(world.terrain(&mut Scratch::default(), pos)))
            });
            world.decorate(ChunkPos { x: cx, z: cz }, &mut region, &|_, _| false);
            column(region[4].as_ref().unwrap())
        }),
        Terrain::Quick(Quick::Flat(flat)) => {
            let ground = column(&flat.generate());
            // Every chunk is the same, so one look is enough.
            ground.unwrap_or([8, flat.spawn_height(), 8])
        }
        Terrain::Quick(Quick::Debug(_)) => [0, 80, 0],
        Terrain::Nether(_) | Terrain::End(_) => unreachable!("a world opens in the overworld"),
    }
}

/// Vanilla's spawn for a new world of this generator's seed.
pub fn find(generator: &Generator) -> [i32; 3] {
    let mut scratch = Scratch::default();
    // The flooded noise probe recorded spawn y 64 with a surface heightmap of 90.
    find_surface(search(generator), 64, |cx, cz| {
        let terrain = generator.generate_with(&mut scratch, cx, cz);
        column(&generation::convert(&terrain, LIGHT_HEIGHT))
    })
}

fn find_surface(
    [x, z]: [i32; 2],
    fallback: i32,
    mut dry_column: impl FnMut(i32, i32) -> Option<[i32; 3]>,
) -> [i32; 3] {
    let [cx, cz] = [x >> 4, z >> 4];
    for [dx, dz] in spiral() {
        let [cx, cz] = [cx + dx, cz + dz];
        if let Some([lx, y, lz]) = dry_column(cx, cz) {
            return [cx * 16 + lx, y, cz * 16 + lz];
        }
    }
    [cx * 16 + 8, fallback, cz * 16 + 8]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The spawns vanilla 26.3 picked for new worlds of these seeds. Vanilla
    /// stands on trees where they grow. Searching before decoration puts
    /// Glowberry on the ground below.
    #[test]
    fn spawns_match_vanilla() {
        const TREE: bool = true;
        let cases: [(i64, [i32; 3], bool); 17] = [
            (0, [-32, 69, 0], TREE),
            (1, [160, 78, 160], TREE),
            (-1, [496, 69, 384], false),
            (42, [-32, 71, 0], false),
            (1234567890123456789, [0, 86, 0], TREE),
            (-4172144997902289642, [-448, 71, -432], false),
            (8091867987493326313, [-32, 66, 80], false),
            // The text seed "patina".
            (-995360679, [0, 71, 0], false),
            (7, [208, 64, 528], false),
            // The search's chunk has water along its first columns.
            (99999, [2, 63, 31], false),
            // Badlands, mountains and beaches: no grass, still the first column.
            (-3101737243867545856, [0, 124, 0], false),
            (8382098646157929331, [208, 65, 240], false),
            (7413017308708126267, [-480, 119, 192], false),
            (-5874417020748066255, [-86, 63, 47], false),
            // All water in the search's chunk: the spiral goes east, south,
            // then west.
            (5672946945686246913, [37, 63, 15], false),
            (6430714337539593691, [209, 63, -273], false),
            (-4178544092784737872, [376, 63, -85], false),
        ];
        let mut wrong = Vec::new();
        for (seed, vanilla, tree) in cases {
            let found = find(&Generator::new(seed));
            let y_ok = if tree {
                found[1] < vanilla[1]
            } else {
                found[1] == vanilla[1]
            };
            if [found[0], found[2]] != [vanilla[0], vanilla[2]] || !y_ok {
                wrong.push((seed, found, vanilla));
            }
        }
        assert!(wrong.is_empty(), "seed, ours, vanilla's: {wrong:?}");
    }

    #[test]
    fn spiral_covers_the_square_once() {
        let order: Vec<_> = spiral().collect();
        assert_eq!(order[..4], [[0, 0], [1, 0], [1, 1], [0, 1]]);
        let mut sorted = order.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!((order.len(), sorted.len()), (121, 121));
        if let Some(path) = std::env::var_os("GLOWBERRY_SPAWN_SCAN") {
            let scan = std::fs::read_to_string(path).unwrap();
            let mut expected: Vec<_> = scan
                .lines()
                .map(|line| {
                    let (x, z) = line.split_once(' ').unwrap();
                    [x.parse::<i32>().unwrap(), z.parse::<i32>().unwrap()]
                })
                .collect();
            let [cx, cz] = expected[0];
            for [x, z] in &mut expected {
                *x -= cx;
                *z -= cz;
            }
            assert_eq!(order, expected);
        }
    }

    #[test]
    fn all_water_spawn_matches_vanilla() {
        // tools/spawn-probe/run.sh surface-scan <directory> flooded
        let expected = if let Some(path) = std::env::var_os("GLOWBERRY_SPAWN_NOISE_SCAN") {
            let dump = std::fs::read_to_string(path).unwrap();
            let coordinates: Vec<_> = dump
                .split_ascii_whitespace()
                .map(|coordinate| coordinate.parse::<i32>().unwrap())
                .collect();
            coordinates.try_into().expect("three spawn coordinates")
        } else {
            [-24, 64, 8]
        };
        let origin = search(&Generator::new(42));
        assert_eq!(find_surface(origin, 64, |_, _| None), expected);
    }

    #[test]
    fn climate_score_matches_vanilla() {
        // tools/spawn-probe/run.sh score 0,0 -0.12 0.5
        let climate = [0, 0, quantise(-0.12), 0, 0, quantise(0.5)];
        assert_eq!(
            MISS_WEIGHT * miss(overworld_spawn_targets(), climate),
            41_943_040_000
        );
    }
}
