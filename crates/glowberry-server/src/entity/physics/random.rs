//! What a body touches and stands on, against reading every block it could.
use glowberry_data::block;

use super::*;
use crate::{
    checks::{Checked, compare, smaller},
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

const BLOCKS: [BlockState; 9] = [
    block::BUBBLE_COLUMN,
    block::HONEY_BLOCK,
    block::SLIME_BLOCK,
    block::WATER,
    block::SOUL_SAND,
    block::STONE,
    block::STONE_SLAB,
    block::OAK_FENCE,
    block::AIR,
];

/// Around a corner where four chunks and two sections meet.
fn draw(rng: &mut Rng) -> Vec<Step> {
    let puts = 1 + rng.below(12);
    let mut steps: Vec<_> = (0..puts)
        .map(|_| Step::Put {
            at: [-3, 13, -3].map(|low| low + rng.below(6) as i32),
            block: BLOCKS[rng.below(BLOCKS.len() as u32) as usize],
        })
        .collect();
    steps.extend((0..20).map(|_| {
        // Sixteenths put a good many of them right against a block.
        let snap = |v: f64| (v * 16.).round() / 16.;
        let exact = rng.below(2) == 0;
        let mut within = |low, high| {
            let v = rng.between_f64(low, high);
            if exact { snap(v) } else { v }
        };
        let min = [-3., 13., -3.].map(|low| within(low, low + 6.));
        let size = [within(0.1, 1.4), within(0.1, 2.)];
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
    // The fourth isn't loaded.
    for (x, z) in [(-1, -1), (0, -1), (-1, 0)] {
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
        let falls = velocity[1] < SLIDE_FROM;
        let acts = |state| column_or_honey(world, state, falls);
        let [mut quick, mut plain] = [velocity; 2];
        let ours = BlockContact::touch(world, bounds, path, &mut quick, acts);
        let want = BlockContact::along(world, bounds, path, &mut plain, |pos| {
            acts(world.block(pos))
        });
        if (&ours, quick) != (&want, plain) {
            return Err(format!(
                "{step:?} left {ours:?} at {quick:?}, not {want:?} at {plain:?}"
            ));
        }
        for moved in [None, Some(path[0])] {
            for reach in [0.000_001, CONTACT, 0.500_001, LONG_REACH] {
                let ours = footing(world, &bounds, moved, reach);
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
        compare(0..1_500, draw, simpler, |steps| run(world, steps));
    });
}
