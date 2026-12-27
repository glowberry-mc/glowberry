//! A bee fits in one air cell. A diagonal needs every adjoining cell
//! clear so a turn cannot cut through the frame of an opening.

use super::{ATTACKING, Flight, FlightGoal, Mob, Rng, Terrain, block_at, flower, has, home};
use crate::block::{DirectionExt, relative};
use crate::entity::mob::navigation::{Destinations, Edges, Navigation, View};
use glowberry_data::{block, property::Direction, tags};
use glowberry_protocol::packets::block::{BlockPos, DIRECTIONS_3D};
use smallvec::smallvec;

pub(in crate::entity::mob::vanilla) struct Air;

pub(in crate::entity::mob::vanilla) fn open(view: &View<'_>, at: BlockPos) -> bool {
    if !view.loaded(at) {
        return false;
    }
    let state = view.terrain.block(at);
    state != block::VOID_AIR
        && state.data().collision.boxes().is_empty()
        && state.data().fluid.is_empty()
        && !tags::block::FIRE.contains(state.block().0)
}

// Parrots and allays also use these edges. Only a worker's attack uses
// the nearest height and a route into the player's carpet.
fn attacking(mob: &Mob) -> bool {
    mob.ty.hooks.flight == Some(FlightGoal::Pollinate) && has(mob, ATTACKING)
}

impl Navigation for Air {
    fn can_plan(&self, _: &dyn Terrain, _: &Mob) -> bool {
        true
    }

    fn keep_route_distance(&self, mob: &Mob) -> bool {
        mob.ty.hooks.flight == Some(FlightGoal::Pollinate)
    }

    fn stop_on_contact(&self, mob: &Mob) -> bool {
        attacking(mob)
    }

    fn start(&self, view: &mut View<'_>, mob: &Mob) -> Option<BlockPos> {
        let origin = block_at(mob.pos);
        if attacking(mob) && mob.pos[1] - f64::from(origin.y) >= 0.5 {
            let above = relative(origin, Direction::Up);
            if open(view, above) {
                return Some(above);
            }
        }
        view.loaded(origin).then_some(origin)
    }

    fn project(&self, view: &mut View<'_>, target: BlockPos) -> Option<BlockPos> {
        open(view, target).then_some(target)
    }

    fn edges(&self, view: &mut View<'_>, mob: &Mob, from: BlockPos) -> Edges {
        let mut edges = Edges::new();
        let attack = attacking(mob);
        // Prefer open air to skimming the floor. The last step onto a
        // flower can still descend to ground level.
        let clear = |at| {
            if open(view, at) {
                return true;
            }
            if !attack || !view.loaded(at) {
                return false;
            }
            let id = view.terrain.block(at).block();
            tags::block::WOOL_CARPETS.contains(id.0)
                || id == block::MOSS_CARPET.block()
                || id == block::PALE_MOSS_CARPET.block()
        };
        let mut add = |at| {
            if !clear(at) {
                return false;
            }
            let below = BlockPos::new(at.x, at.y - 1, at.z);
            edges.push((at, if clear(below) { 0.0 } else { 1.0 }));
            true
        };
        let mut free = [false; 6];
        let mut diagonal = [[false; 6]; 6];
        // Where two cells are equally close to a blocked target, an
        // attacking worker tries the level approach before dropping.
        let directions = if attack {
            use Direction::*;
            [North, South, West, East, Down, Up]
        } else {
            DIRECTIONS_3D
        };
        for (i, face) in directions.into_iter().enumerate() {
            let side = relative(from, face);
            if !add(side) {
                continue;
            }
            free[i] = true;
            for (j, &other) in directions[..i].iter().enumerate() {
                if !free[j] || face.opposite() == other {
                    continue;
                }
                let corner = relative(side, other);
                if !add(corner) {
                    continue;
                }
                diagonal[i][j] = true;
                // A climb across a diagonal needs all three edges clear.
                for (k, &third) in directions[..j].iter().enumerate() {
                    if diagonal[i][k] && diagonal[j][k] {
                        add(relative(corner, third));
                    }
                }
            }
        }
        edges
    }

    fn waypoint(&self, _: &dyn Terrain, _: &Mob, node: BlockPos) -> [f64; 3] {
        [
            f64::from(node.x) + 0.5,
            f64::from(node.y),
            f64::from(node.z) + 0.5,
        ]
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
        // Distant memories guide the next few legs of the search. Only
        // a fresh local sighting starts the timed pollination attempt.
        let flight = Flight::of(mob);
        let remembered = flower(mob).filter(|_| (600..3600).contains(&flight.elapsed));
        // A worker can turn back as it pulls away from a blocked flower.
        // The ordinary search delay is at most 60 ticks.
        if (600..3600).contains(&flight.elapsed) && flight.search_delay > 60 {
            forward = [0.0, 0.0];
        }
        if let Some(plant) = remembered {
            forward = [f64::from(plant.x - start.x), f64::from(plant.z - start.z)];
        }
        let worker = mob.ty.hooks.flight == Some(FlightGoal::Pollinate);
        let depth = if worker { 4 } else { 5 };
        let mut first = None;
        let mut landing = None;
        for _ in 0..10 {
            let dx = rng.between(-8, 7) as i32;
            let dz = rng.between(-8, 7) as i32;
            let along = f64::from(dx) * forward[0] + f64::from(dz) * forward[1];
            let across = f64::from(dx) * forward[1] - f64::from(dz) * forward[0];
            if along < 0.0 || (remembered.is_some() && along < across.abs()) {
                continue;
            }
            let mut at = BlockPos::new(start.x + dx, start.y, start.z + dz);
            let dy = rng.between(-6, 3) as i32;
            // A wall can draw a worker towards the air above it. Keep the
            // first ordinary landing point as a fallback.
            if dy >= 0 && !open(view, at) {
                for _ in 0..8 {
                    at.y += 1;
                    if open(view, at) {
                        break;
                    }
                }
            }
            let raised = at.y > start.y;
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
            if raised {
                return smallvec![at];
            }
            // At five blocks above grass, about one worker in five
            // chooses open sky. Prefer a low landing on the first two
            // candidates, without forcing a descent from a high nest.
            if landing.is_none() {
                if (1..=depth).any(|dy| !open(view, BlockPos::new(at.x, at.y - dy, at.z))) {
                    landing = Some(at);
                } else if worker {
                    landing = first;
                }
                first.get_or_insert(at);
            }
        }
        landing.or(first).into_iter().collect()
    }

    fn step_height(&self) -> f64 {
        0.6
    }
}
