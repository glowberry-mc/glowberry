//! What a body touches and stands on, against reading every block it could.
use glowberry_data::block;

use super::*;
use crate::{
    checks::{Checked, compare, smaller},
    entity::current::Immersion,
    rng::Rng,
    world::{World, chunk::ChunkPos, tests::scratch_world},
};

#[derive(Clone, Copy, Debug)]
enum Step {
    Put {
        at: [i32; 3],
        block: BlockState,
    },
    /// A body that has come to `min` and moved by `delta` of what it `wanted`.
    Move {
        min: [f64; 3],
        size: [f64; 2],
        delta: [f64; 3],
        wanted: [f64; 3],
        velocity: [f64; 3],
    },
}

const BLOCKS: [BlockState; 16] = [
    block::BUBBLE_COLUMN,
    block::HONEY_BLOCK,
    block::SLIME_BLOCK,
    block::WATER,
    block::LAVA,
    block::KELP,
    block::SOUL_SAND,
    block::STONE,
    block::STONE_SLAB,
    block::OAK_FENCE,
    block::AIR,
    block::FARMLAND,
    block::HOPPER,
    block::BAMBOO,
    block::POINTED_DRIPSTONE,
    block::SULFUR_SPIKE,
];

/// Around a corner where four chunks and two sections meet.
fn draw(rng: &mut Rng, heights: [i32; 3]) -> Vec<Step> {
    let low = [-35, heights[rng.below(3) as usize] - 3, -35];
    let puts = 1 + rng.below(12);
    let mut steps: Vec<_> = (0..puts)
        .map(|_| Step::Put {
            at: low.map(|low| low + rng.below(6) as i32),
            block: match BLOCKS[rng.below(BLOCKS.len() as u32) as usize] {
                block::STONE_SLAB if rng.below(2) == 0 => {
                    "stone_slab[waterlogged=true]".parse().unwrap()
                }
                block::LAVA => block::LAVA
                    .with_str("level", &rng.below(16).to_string())
                    .unwrap(),
                other => other,
            },
        })
        .collect();
    steps.extend((0..20).map(|i| {
        // Sixteenths put a good many of them right against a block.
        let snap = |v: f64| (v * 16.).round() / 16.;
        let exact = rng.below(2) == 0;
        let mut within = |low, high| {
            let v = rng.between_f64(low, high);
            if exact { snap(v) } else { v }
        };
        let min = low.map(f64::from).map(|low| within(low, low + 6.));
        // The first sweep always exceeds the 256 block shortcut.
        let size = if i == 0 {
            [within(7., 9.), within(7., 9.)]
        } else {
            [within(0.1, 1.4), within(0.1, 2.)]
        };
        let far = within(0.1, 3.);
        let delta = [(); 3].map(|()| within(-far, far));
        let wanted = delta.map(|v| v + within(-0.2, 0.2));
        let velocity = [(); 3].map(|()| within(-0.8, 0.4));
        Step::Move {
            min,
            size,
            delta: delta.map(|v| if v.abs() < far / 4. { 0. } else { v }),
            wanted,
            velocity,
        }
    }));
    steps
}

fn simpler(step: &Step) -> Vec<Step> {
    let Step::Move {
        min,
        size,
        delta,
        wanted,
        velocity,
    } = *step
    else {
        return Vec::new();
    };
    (0..3)
        .flat_map(|i| smaller(delta[i]).map(move |v| (i, v)))
        .map(|(i, v)| {
            let mut delta = delta;
            delta[i] = v;
            Step::Move {
                min,
                size,
                delta,
                wanted,
                velocity,
            }
        })
        .collect()
}

/// [`footing`] with every block looked up as it comes.
fn plain_footing(
    terrain: &dyn Terrain,
    bounds: &Aabb,
    moved: Option<[f64; 3]>,
    reach: f64,
) -> BlockState {
    let centre = |bounds: &Aabb, i: usize| (bounds.min[i] + bounds.max[i]) / 2.;
    let [x, z] = [0, 2].map(|i| centre(bounds, i));
    let y = bounds.min[1];
    let block = |x, y, z| terrain.block(BlockPos::new(x, y, z));
    let mut column = [cell(x), cell(z)];
    if let Some(moved) = moved
        && !is_full_block(block(column[0], cell(y - 1e-6), column[1]))
    {
        for back in [[0.; 3], moved] {
            let mut sole = *bounds;
            for i in [0, 2] {
                sole.min[i] -= back[i];
                sole.max[i] -= back[i];
            }
            (sole.min[1], sole.max[1]) = (y - 1e-6, y);
            let away = |at: &[i32; 2]| {
                (f64::from(at[0]) + 0.5 - x).powi(2) + (f64::from(at[1]) + 0.5 - z).powi(2)
            };
            let nearest = block_collisions(terrain, &sole)
                .map(|b| [0, 2].map(|i| cell(centre(&b, i))))
                .min_by(|a, b| away(a).total_cmp(&away(b)));
            if let Some(nearest) = nearest {
                column = nearest;
                break;
            }
        }
    }
    block(column[0], cell(y - reach), column[1])
}

fn run(world: &mut World, steps: &[Step]) -> Checked {
    // Outside the scratch world’s preloaded chunks, leaving (-2, -2) unloaded.
    for (x, z) in [(-3, -3), (-2, -3), (-3, -2)] {
        world.add_test_chunk(ChunkPos { x, z }, 0);
    }
    for step in steps {
        let (bounds, path, velocity) = match *step {
            Step::Put {
                at: [x, y, z],
                block,
            } => {
                world.set_block(BlockPos::new(x, y, z), block);
                continue;
            }
            Step::Move {
                min,
                size: [width, height],
                delta,
                wanted,
                velocity,
            } => {
                let max = [min[0] + width, min[1] + height, min[2] + width];
                (Aabb { min, max }, [delta, wanted], velocity)
            }
        };
        let world: &World = world;
        let [delta, wanted] = path;
        let before = Immersion::of(world, bounds);
        if before.lava().is_none()
            && before.enters_lava(world, bounds, delta, wanted)
                != Immersion::plain_lava(world, bounds, delta, wanted)
        {
            return Err(format!("{step:?} disagrees on lava contact"));
        }
        let falls = velocity[1] < SLIDE_FROM;
        let acts = |state| column_or_honey(world, state, falls);
        let [mut quick, mut plain] = [velocity; 2];
        let ours = BlockContact::touch::<false>(world, bounds, path, &mut quick, acts);
        let want = BlockContact::along(world, bounds, path, &mut plain, |pos| {
            acts(world.block(pos))
        });
        if (&ours, quick) != (&want, plain) {
            return Err(format!(
                "{step:?} left {ours:?} at {quick:?}, not {want:?} at {plain:?}"
            ));
        }
        for moved in [None, Some(path[0]), Some([0.; 3])] {
            let mut floor = Floor::new(world, &bounds, moved.unwrap_or_default(), moved.is_some());
            if moved == Some([0.; 3]) && floor.item_stuck() != is_stuck(world, &bounds) {
                return Err(format!("{step:?} disagrees on clearance"));
            }
            for reach in [CONTACT, REACH, LONG_REACH, 0.000_001] {
                let ours = floor.at(reach);
                let want = plain_footing(world, &bounds, moved, reach);
                if ours != want {
                    return Err(format!(
                        "{step:?} stands on {ours:?} within {reach}, not {want:?}"
                    ));
                }
            }
        }
    }
    Ok(())
}

#[test]
fn contact_matches_reading_every_block() {
    scratch_world("random-contact", |world| {
        let heights = [world.min_y(), 16, world.max_y()];
        compare(
            0..1_500,
            |rng| draw(rng, heights),
            simpler,
            |steps| run(world, steps),
        );
    });
}

#[test]
fn contact_at_coordinate_limits() {
    let grid = tests::Grid::default();
    let mut blocks = Blocks::new(&grid);
    assert!(BlockContact::nears(
        &mut blocks,
        [[i32::MIN; 3], [i32::MAX; 3]],
        false,
        &|_| None
    ));
    let bounds = Aabb {
        min: [f64::from(i32::MAX); 3],
        max: [f64::from(i32::MAX) + 1.; 3],
    };
    let mut velocity = [0.; 3];
    assert_eq!(
        BlockContact::apply(&grid, bounds, [[0.; 3]; 2], false, &mut velocity),
        BlockContact::default()
    );
}

#[test]
fn a_resting_item_beside_shifted_bamboo_stands_on_the_neighbour() {
    let mut grid = tests::Grid::default();
    grid.0.insert((-8, 100, 3), block::BAMBOO);
    grid.0.insert((-9, 100, 3), block::STONE);
    // The baked stalk would overlap the item. Here it is east of the sole.
    let bounds = Aabb {
        min: [-8.05, 101., 3.125],
        max: [-7.8, 101.25, 3.375],
    };
    let mut floor = Floor::new(&grid, &bounds, [0.; 3], true);
    assert!(!floor.item_stuck());
    let expected = plain_footing(&grid, &bounds, Some([0.; 3]), CONTACT);
    assert_eq!(expected, block::STONE);
    assert_eq!(floor.at(CONTACT), expected);
}
