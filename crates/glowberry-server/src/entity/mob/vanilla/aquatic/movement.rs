//! Water paths use the shared bounded search. School members in sight of
//! their leader take a direct heading, with no individual route to store.

use super::*;
use crate::block::relative;
use glowberry_protocol::packets::block::DIRECTIONS_3D;
use navigation::{Destinations, Edges, Navigation, Step, View};

pub(in crate::entity::mob::vanilla) struct Water {
    pub amphibious: bool,
    /// Leaves the water of its own accord and wanders on land.
    pub ashore: bool,
    pub ground: &'static navigation::Ground,
    /// How far it roams along the ground and up or down.
    pub reach: [i64; 2],
    /// Moves a point in the air or the ground to the nearest surface.
    pub settles: bool,
    /// Heads for the first open point it draws, not the nearest of ten.
    pub first: bool,
    /// Never cuts a corner on land, and turns for the next cell half its width
    /// from the middle of this one, though it aims for the far corner.
    pub square: bool,
}

impl Water {
    pub const FISH: Self = Self {
        amphibious: false,
        ashore: false,
        ground: &navigation::FARM_GROUND,
        reach: [10, 5],
        settles: false,
        first: false,
        square: false,
    };
    /// Wide, steep legs through open water.
    pub const SEA: Self = Self {
        reach: [10, 7],
        first: true,
        ..Self::FISH
    };
    pub const AXOLOTL: Self = Self {
        amphibious: true,
        ..Self::FISH
    };
    /// At home in water and on land, stepping up whole blocks.
    pub const SHORE: Self = Self {
        ashore: true,
        ground: &navigation::GOLEM_GROUND,
        reach: [10, 7],
        settles: true,
        ..Self::AXOLOTL
    };
    /// Roams the open sea and only comes ashore with somewhere to go.
    pub const BEACH: Self = Self {
        reach: [16, 3],
        settles: false,
        square: true,
        ..Self::SHORE
    };
}

fn open(view: &View<'_>, pos: BlockPos) -> bool {
    if !view.loaded(pos) {
        return false;
    }
    let state = view.terrain.block(pos).data();
    state.fluid.is_water() && state.collision.boxes().is_empty()
}

// A bank is solid at the waterline with space for the drowned above it.
fn bank(view: &View<'_>, pos: BlockPos) -> bool {
    if !view.loaded(pos) {
        return false;
    }
    let state = |dy| {
        view.terrain
            .block(BlockPos::new(pos.x, pos.y + dy, pos.z))
            .data()
    };
    !state(0).fluid.is_water()
        && state(0).collision.boxes().is_empty()
        && !state(-1).collision.boxes().is_empty()
        && state(1).collision.boxes().is_empty()
}

/// Sinks a point in the air and lifts one in the ground to the surface.
fn settle(view: &View<'_>, mut pos: BlockPos) -> Option<BlockPos> {
    let mut rise = 0;
    for _ in 0..8 {
        if open(view, pos) || bank(view, pos) {
            return Some(pos);
        }
        if rise == 0 {
            let solid = !view.terrain.block(pos).data().collision.boxes().is_empty();
            rise = if solid { 1 } else { -1 };
        }
        pos.y += rise;
    }
    None
}

impl Navigation for Water {
    fn can_plan(&self, terrain: &dyn Terrain, mob: &Mob) -> bool {
        !mob.ty.hooks.swimmer.is_some_and(|kind| kind.jet)
            && (mob.travel_fluid(terrain) == Some(TravelFluid::Water) || self.amphibious)
    }

    fn start(&self, view: &mut View<'_>, mob: &Mob) -> Option<BlockPos> {
        if self.amphibious && mob.travel_fluid(view.terrain) != Some(TravelFluid::Water) {
            let at = self.ground.start(view, mob)?;
            if !view.terrain.block(at).data().is_air() {
                return Some(at);
            }
            let at = self.ground.project(view, at)?;
            let below = BlockPos::new(at.x, at.y - 1, at.z);
            return Some(if open(view, below) { below } else { at });
        }
        self.project(view, block_at(mob.pos))
    }

    fn project(&self, view: &mut View<'_>, target: BlockPos) -> Option<BlockPos> {
        if open(view, target) {
            Some(target)
        } else if self.amphibious {
            self.ground.project(view, target)
        } else {
            None
        }
    }

    fn edges(&self, view: &mut View<'_>, mob: &Mob, from: BlockPos) -> Edges {
        if self.amphibious && !open(view, from) {
            let mut edges = self.ground.edges(view, mob, from);
            if self.square {
                edges.retain(|(to, _)| to.x == from.x || to.z == from.z);
            }
            return edges;
        }
        DIRECTIONS_3D
            .into_iter()
            .filter_map(|face| {
                let next = relative(from, face);
                if open(view, next) {
                    return Some((next, 0.0));
                }
                if (mob.ty.hooks.seeks_shore || self.ashore)
                    && next.y == from.y
                    && !open(view, BlockPos::new(from.x, from.y + 1, from.z))
                {
                    let step = BlockPos::new(next.x, next.y + 1, next.z);
                    return bank(view, step).then_some((step, 0.0));
                }
                None
            })
            .collect()
    }

    fn waypoint(&self, terrain: &dyn Terrain, mob: &Mob, at: BlockPos) -> [f64; 3] {
        if self.amphibious && !terrain.block(at).data().fluid.is_water() {
            return self.ground.waypoint(terrain, mob, at);
        }
        [
            f64::from(at.x) + 0.5,
            f64::from(at.y) + 0.25,
            f64::from(at.z) + 0.5,
        ]
    }

    fn passed(&self, mob: &Mob, node: BlockPos, [x, y, z]: [f64; 3]) -> bool {
        mob.at_waypoint(if self.square {
            [f64::from(node.x) + 0.5, y, f64::from(node.z) + 0.5]
        } else {
            [x, y, z]
        })
    }

    fn sample(&self, view: &mut View<'_>, mob: &Mob, rng: &mut Rng, _: bool) -> Destinations {
        let at = block_at(mob.pos);
        let mut points = Destinations::new();
        let [far, deep] = self.reach;
        if self.ashore {
            if mob.travel_fluid(view.terrain) != Some(TravelFluid::Water) {
                return self.ground.sample(view, mob, rng, false);
            }
            for _ in 0..10 {
                let pos = BlockPos::new(
                    at.x + rng.between(-far, far) as i32,
                    at.y + rng.between(-deep, deep) as i32,
                    at.z + rng.between(-far, far) as i32,
                );
                let found = if self.settles {
                    settle(view, pos)
                } else {
                    Some(pos)
                };
                points.extend(found.filter(|&pos| self.settles || open(view, pos)));
            }
            return points;
        }
        if self.amphibious && mob.travel_fluid(view.terrain) != Some(TravelFluid::Water) {
            // In darkness most walks stay on land. One water search in four
            // fits the crossings over 400 ticks, including repeat walks.
            if mob.ty.hooks.seeks_shore && !view.terrain.bright_outside() && rng.below(4) != 0 {
                return self.ground.sample(view, mob, rng, false);
            }
            // Look for a shore on this level or a short drop below it.
            let mut best = i32::MAX;
            for dx in -6..=6 {
                for dz in -6..=6 {
                    for dy in -2..=0 {
                        let distance = dx * dx + dy * dy + dz * dz;
                        let pos = BlockPos::new(at.x + dx, at.y + dy, at.z + dz);
                        if distance < best && open(view, pos) {
                            best = distance;
                            points.clear();
                            points.push(pos);
                        }
                    }
                }
            }
            if !points.is_empty() {
                return points;
            }
            return self.ground.sample(view, mob, rng, false);
        }
        if mob.ty.hooks.seeks_shore && !view.terrain.bright_outside() {
            // A resting drowned sinks before the next route search. Look for
            // the waterline above it, then for a walkable bank at that height.
            let mut surface = at;
            while surface.y < at.y + 8 && open(view, BlockPos::new(at.x, surface.y + 1, at.z)) {
                surface.y += 1;
            }
            for radius in 1..=8 {
                for offset in -radius..radius {
                    for (x, z) in [
                        (radius, offset),
                        (-radius, -offset),
                        (offset, -radius),
                        (-offset, radius),
                    ] {
                        let pos = BlockPos::new(at.x + x, surface.y + 1, at.z + z);
                        if bank(view, pos) {
                            points.push(pos);
                            return points;
                        }
                    }
                }
            }
        }
        // Try ten samples first as usual; if none are open, keep looking up to
        // 64. This fitted fallback compensates for Glowberry's water edges
        // using only six faces while vanilla also steps diagonally in the
        // horizontal plane.
        for attempt in 0..64 {
            let pos = BlockPos::new(
                at.x + rng.between(-far, far) as i32,
                at.y + rng.between(-deep, deep) as i32,
                at.z + rng.between(-far, far) as i32,
            );
            if pos != at && open(view, pos) {
                points.push(pos);
                if self.first {
                    break;
                }
            }
            if attempt >= 9 && !points.is_empty() {
                break;
            }
        }
        points
    }

    fn step_height(&self) -> f64 {
        self.ground.step_height
    }
}

impl Swimmer {
    pub fn steer(&self, mob: &mut Mob, step: Option<Step>, wet: bool, rng: &mut Rng) -> bool {
        if let Some(custom) = self.steer {
            return custom(mob, step, wet, rng);
        }
        mob.panic_ticks = mob.panic_ticks.saturating_sub(1);
        if !wet {
            if mob.on_ground && self.flop.is_some() {
                mob.vel[1] += 0.4;
                mob.vel[0] += rng.between_f64(-0.05, 0.05);
                mob.vel[2] += rng.between_f64(-0.05, 0.05);
                mob.on_ground = false;
                return true;
            }
            return false;
        }
        if self.jet || playing_dead(mob) {
            return false;
        }
        if !self.amphibious {
            mob.vel[1] += 0.005;
        }
        // A fish builds up to cruising speed over several strokes.
        let stroke = &mut mob.goals.0[2];
        let Some(step) = step else {
            *stroke = 0;
            return false;
        };
        *stroke += (255 - *stroke).div_ceil(8);
        let power = f64::from(*stroke) / 255.;
        let [x, y, z] = std::array::from_fn(|i| step.point[i] - mob.pos[i]);
        let horizontal = x.hypot(z);
        let distance = horizontal.hypot(y);
        if distance < 0.05 {
            return false;
        }
        mob.yaw = approach_angle(mob.yaw, heading(x, z), 45.0);
        mob.head_yaw = mob.yaw;
        mob.pitch = approach_angle(mob.pitch, -y.atan2(horizontal).to_degrees() as f32, 10.0);
        let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
        let thrust = step.speed
            * if self.amphibious {
                self.stroke
            } else if self.growth == Growth::Larva {
                0.010
            } else {
                0.014 * power
            };
        mob.vel[0] -= sin * thrust * horizontal / distance;
        mob.vel[2] += cos * thrust * horizontal / distance;
        mob.vel[1] += thrust * y / distance;
        false
    }

    pub fn drift(&self, terrain: &dyn Terrain, mob: &mut Mob, rng: &mut Rng) {
        if let Some(custom) = self.drift {
            custom(terrain, mob, rng);
            return;
        }
        if !self.jet {
            mob.vel = mob.vel.map(|v| v * 0.9);
            if !self.amphibious {
                mob.vel[1] -= 0.005;
            }
            return;
        }
        // Squid alternate a short stroke and a longer glide. The yaw and
        // pitch retain the swimming direction even at the end of the glide.
        let fleeing = mob.panicking();
        if mob.state[2] == 0 {
            let period = 40 + rng.below(20) as u8;
            mob.state[2] = period;
            mob.state[3] = period / 2;
            if !fleeing && (mob.ticks == 1 || rng.below(3) != 0 || mob.on_ground) {
                mob.yaw = rng.next_f32() * 360.0;
                mob.head_yaw = mob.yaw;
                mob.pitch = (rng.next_f32() - 0.5) * 60.0;
            }
        }
        mob.state[2] -= 1;
        let remaining = mob.state[2];
        let glide = mob.state[3];
        if (glide..glide + glide / 4).contains(&remaining) {
            let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
            let pitch = f64::from(mob.pitch).to_radians();
            let (horizontal, vertical) = if fleeing {
                let speed = (f64::from(mob.state[4]) / 100.).min(1.);
                mob.state[4] = (speed * 111.).round() as u8;
                let rise = -speed * pitch.sin();
                let [x, y, z] = mob.pos;
                let ahead = [x, y + rise.signum(), z];
                // Level off near the surface or the bottom of the pool.
                (
                    speed * pitch.cos(),
                    if terrain.block(block_at(ahead)).data().fluid.is_water() {
                        rise
                    } else {
                        0.
                    },
                )
            } else {
                (0.19, -0.19 * pitch.sin())
            };
            mob.vel = [-sin * horizontal, vertical, cos * horizontal];
        } else if remaining < glide {
            mob.vel = mob.vel.map(|v| v * 0.9);
        }
    }
}
