//! A bee fits in one air cell. Diagonals need both adjoining
//! cells clear so a turn cannot cut through the frame of an opening.

use super::{Mob, Rng, Terrain, block_at, home};
use crate::block::{DirectionExt, relative};
use crate::entity::mob::navigation::{Destinations, Edges, Navigation, View};
use glowberry_data::{block, tags};
use glowberry_protocol::packets::block::{BlockPos, DIRECTIONS_3D};
use smallvec::smallvec;

pub(super) struct Air;

fn open(view: &View<'_>, at: BlockPos) -> bool {
    if !view.loaded(at) {
        return false;
    }
    let state = view.terrain.block(at);
    state != block::VOID_AIR
        && state.data().collision.boxes().is_empty()
        && state.data().fluid.is_empty()
        && !tags::block::FIRE.contains(state.block().0)
}

impl Navigation for Air {
    fn can_plan(&self, _: &dyn Terrain, _: &Mob) -> bool {
        true
    }

    fn start(&self, view: &mut View<'_>, mob: &Mob) -> Option<BlockPos> {
        let origin = block_at(mob.pos);
        view.loaded(origin).then_some(origin)
    }

    fn project(&self, view: &mut View<'_>, target: BlockPos) -> Option<BlockPos> {
        open(view, target).then_some(target)
    }

    fn edges(&self, view: &mut View<'_>, _: &Mob, from: BlockPos) -> Edges {
        let mut edges = Edges::new();
        let mut free = [false; 6];
        for (index, face) in DIRECTIONS_3D.into_iter().enumerate() {
            let side = relative(from, face);
            if !open(view, side) {
                continue;
            }
            free[index] = true;
            edges.push((side, 0.0));
            for (&other, &clear) in DIRECTIONS_3D.iter().zip(&free[..index]) {
                if clear && face.opposite() != other {
                    let corner = relative(side, other);
                    if open(view, corner) {
                        edges.push((corner, 0.0));
                    }
                }
            }
        }
        edges
    }

    fn waypoint(&self, _: &dyn Terrain, mob: &Mob, node: BlockPos) -> [f64; 3] {
        let mut point = [node.x, node.y, node.z].map(|v| f64::from(v) + 0.5);
        point[1] -= mob.dimensions()[1] * 0.5;
        point
    }

    fn sample(&self, view: &mut View<'_>, mob: &Mob, rng: &mut Rng, _: bool) -> Destinations {
        let start = block_at(mob.pos);
        // Flight traces show a forward half-circle, turning back towards
        // home only on longer excursions. The median horizontal leg is 6.4.
        let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
        let mut forward = [-sin, cos];
        if let Some(hive) = home(mob) {
            let dx = hive.x - start.x;
            let dz = hive.z - start.z;
            if f64::from(dx).hypot(f64::from(dz)) >= 24.0 {
                forward = [f64::from(dx), f64::from(dz)];
            }
        }
        let mut fallback = Destinations::new();
        for _ in 0..10 {
            let dx = rng.between(-8, 8) as i32;
            let dz = rng.between(-8, 8) as i32;
            if f64::from(dx) * forward[0] + f64::from(dz) * forward[1] < 0.0 {
                continue;
            }
            let mut at = BlockPos::new(start.x + dx, start.y, start.z + dz);
            let dy = rng.between(-6, 4) as i32;
            // Keep the endpoint on this side of a floor or ceiling.
            for _ in 0..dy.abs() {
                let next = BlockPos::new(at.x, at.y + dy.signum(), at.z);
                if !open(view, next) {
                    break;
                }
                at = next;
            }
            if !open(view, at) {
                continue;
            }
            // Prefer targets near the surface, especially under a canopy.
            if (1..=5).any(|depth| !open(view, BlockPos::new(at.x, at.y - depth, at.z))) {
                return smallvec![at];
            }
            if fallback.is_empty() {
                fallback.push(at);
            }
        }
        fallback
    }

    fn step_height(&self) -> f64 {
        0.0
    }
}
