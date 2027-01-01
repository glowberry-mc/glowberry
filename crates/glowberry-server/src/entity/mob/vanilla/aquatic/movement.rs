//! Water paths use the shared bounded search. School members in sight of
//! their leader take a direct heading, with no individual route to store.

use super::*;
use crate::block::relative;
use glowberry_protocol::packets::block::DIRECTIONS_3D;
use navigation::{Afloat, Costs, Destinations, Edges, Ground, Navigation, Step, Surface, View};

pub(in crate::entity::mob::vanilla) struct Water {
    pub amphibious: bool,
    /// Leaves the water of its own accord and wanders on land.
    pub ashore: bool,
    pub ground: &'static Ground,
    /// How far it roams along the ground and up or down.
    pub reach: [i64; 2],
    /// Moves a point in the air or the ground to the nearest surface.
    pub settles: bool,
    pub dry_stroll: fn(&Mob) -> bool,
    /// Heads for the first open point it draws, not the nearest of ten.
    pub first: bool,
    /// Try a second set of destinations when every sample fell outside the pool.
    pub retry_dry: bool,
    /// Follows a partial route towards dry targets when no water was drawn.
    pub dives: bool,
}

/// What the amphibious make of dry land. Water is ground to them, so a route
/// stays at the surface instead of dropping to the bed.
const fn land(costs: Costs, over: Option<TagKey>) -> Ground {
    Ground {
        float: true,
        step_height: 1.0,
        costs,
        afloat: Some(Afloat { over }),
        ..navigation::HEAVY_GROUND
    }
}

impl Water {
    /// A diving swimmer can finish in the air cell just above open water.
    fn swim_cost(&self, view: &View<'_>, at: BlockPos) -> Option<f32> {
        if open(view, at) {
            return Some(0.);
        }
        (self.dives
            && view.loaded(at)
            && view.terrain.block(at).data().is_air()
            && open(view, BlockPos::new(at.x, at.y - 1, at.z)))
        .then_some(12.)
    }

    pub const FISH: Self = Self {
        amphibious: false,
        ashore: false,
        ground: &navigation::FARM_GROUND,
        reach: [10, 5],
        settles: false,
        dry_stroll: |_| false,
        first: false,
        retry_dry: false,
        dives: false,
    };
    /// Wide, steep legs through open water.
    pub const SEA: Self = Self {
        reach: [10, 7],
        first: true,
        ..Self::FISH
    };
    pub const AXOLOTL: Self = Self {
        amphibious: true,
        ground: &land(Costs::TIMID.with(&[Surface::Water], 0), None),
        ..Self::SEA
    };
    pub const DROWNED: Self = Self {
        ground: &land(Costs::USUAL.with(&[Surface::Water], 0), None),
        reach: Self::FISH.reach,
        first: false,
        ..Self::AXOLOTL
    };
    /// At home in water and on land.
    pub const SHORE: Self = Self {
        ashore: true,
        ground: &land(
            Costs::TIMID
                .with(&[Surface::Water], 4)
                .with(&[Surface::Trapdoor], -1),
            // It leaps onto these instead.
            Some(glowberry_data::tags::block::FROG_PREFER_JUMP_TO),
        ),
        reach: [10, 7],
        settles: true,
        ..Self::AXOLOTL
    };
    /// Roams the open sea and only comes ashore with somewhere to go.
    pub const BEACH: Self = Self {
        ground: &land(
            Costs::TIMID
                .with(&[Surface::Water], 0)
                .with(&[Surface::OpenDoor], -1),
            None,
        ),
        reach: [16, 3],
        settles: false,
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

fn nearby_bank(view: &View<'_>, at: BlockPos) -> Option<BlockPos> {
    for radius in 1..=8 {
        for offset in (0..=radius).flat_map(|i| [i, -i]) {
            for (x, z) in [
                (radius, offset),
                (-radius, offset),
                (offset, -radius),
                (offset, radius),
            ] {
                let pos = BlockPos::new(at.x + x, at.y + 1, at.z + z);
                if bank(view, pos) {
                    return Some(pos);
                }
            }
        }
    }
    None
}

/// Sinks a point in the air and lifts one in the ground to the surface.
fn settle(view: &View<'_>, mut pos: BlockPos) -> Option<BlockPos> {
    let mut rise = 0;
    for _ in 0..8 {
        // An air target stops above the water. A submerged one stays below it.
        if open(view, pos)
            || bank(view, pos)
            || (view.terrain.block(pos).data().is_air()
                && open(view, BlockPos::new(pos.x, pos.y - 1, pos.z)))
        {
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
            && (mob.travel_fluid(terrain) == Some(TravelFluid::Water)
                || self.amphibious
                || self.dives && !mob.on_ground)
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
        if self.dives {
            // Rounding down would drop a course a block whenever the swimmer
            // dips just below its waypoint. It can start above the surface.
            let [x, y, z] = mob.pos;
            return Some(block_at([x, y + 0.5, z]));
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
        if self.amphibious {
            return self.ground.edges(view, mob, from);
        }
        let mut edges = Edges::new();
        let free = DIRECTIONS_3D.map(|face| {
            let side = relative(from, face);
            if let Some(cost) = self.swim_cost(view, side) {
                edges.push((side, cost));
                true
            } else {
                false
            }
        });
        // Only horizontal turns can cut a corner. Both adjoining faces
        // must be clear, even for a fish narrower than half a block.
        let [_, _, north, south, west, east] = free;
        for (dx, dz, clear) in [
            (1, -1, north && east),
            (1, 1, east && south),
            (-1, 1, south && west),
            (-1, -1, west && north),
        ] {
            let corner = BlockPos::new(from.x + dx, from.y, from.z + dz);
            if clear && let Some(cost) = self.swim_cost(view, corner) {
                edges.push((corner, cost));
            }
        }
        edges
    }

    fn waypoint(&self, terrain: &dyn Terrain, mob: &Mob, at: BlockPos) -> [f64; 3] {
        if self.amphibious && !terrain.block(at).data().fluid.is_water() {
            return self.ground.waypoint(terrain, mob, at);
        }
        [
            f64::from(at.x) + 0.5,
            f64::from(at.y) + if self.settles || self.dives { 0. } else { 0.25 },
            f64::from(at.z) + 0.5,
        ]
    }

    fn passed(&self, mob: &Mob, node: BlockPos, [_, y, _]: [f64; 3]) -> bool {
        // A walk to shore follows the columns of the surface route while sinking.
        let y = if mob.ty.hooks.seeks_shore && mob.state[1] == 0 && mob.pos[1] < y {
            mob.pos[1]
        } else {
            y
        };
        mob.at_waypoint([f64::from(node.x) + 0.5, y, f64::from(node.z) + 0.5])
    }

    fn sample(&self, view: &mut View<'_>, mob: &Mob, rng: &mut Rng, _: bool) -> Destinations {
        let at = block_at(mob.pos);
        let mut points = Destinations::new();
        let [far, deep] = self.reach;
        if self.ashore {
            // A stroll from the bank can take an amphibian back into the pool.
            let wet = mob.travel_fluid(view.terrain) == Some(TravelFluid::Water);
            if !wet && !self.settles {
                return self.ground.sample(view, mob, rng, false);
            }
            let dry = !wet && (self.dry_stroll)(mob);
            // At the surface a short swim to the bank takes precedence
            // over picking another place in the pool.
            let submerged = self.settles && open(view, BlockPos::new(at.x, at.y + 1, at.z));
            if self.settles
                && wet
                && !submerged
                && let Some(edge) = nearby_bank(view, at)
            {
                points.push(edge);
                return points;
            }
            for _ in 0..10 {
                let pos = BlockPos::new(
                    at.x + rng.between(-far, far) as i32,
                    at.y + rng.between(-deep, deep) as i32,
                    at.z + rng.between(-far, far) as i32,
                );
                let found = if self.settles {
                    // The first trip in both pool recordings aimed at the surface.
                    let y = if submerged && mob.ticks <= 25 {
                        at.y + deep as i32
                    } else {
                        pos.y
                    };
                    let guess = BlockPos::new(pos.x, y, pos.z);
                    // From land a guess can rise through the ground, but
                    // only a pool can draw an unsupported guess down.
                    settle(view, guess).filter(|at| {
                        // Carriers sometimes aim at the air above a pool,
                        // but never at a submerged cell on their first walk.
                        if dry {
                            return !open(view, *at);
                        }
                        wet || open(view, *at)
                            || open(view, BlockPos::new(at.x, at.y - 1, at.z))
                            || view
                                .terrain
                                .block(BlockPos::new(pos.x, y - 1, pos.z))
                                .data()
                                .is_solid()
                    })
                } else {
                    Some(pos)
                };
                points.extend(found.filter(|&pos| self.settles || open(view, pos)));
                if self.settles && !points.is_empty() {
                    break;
                }
            }
            return points;
        }
        if self.amphibious && mob.travel_fluid(view.terrain) != Some(TravelFluid::Water) {
            // Daylight has a separate water goal. In darkness about a
            // third crossed before going idle, with roughly half of
            // ordinary stroll attempts looking for a pool.
            if mob.ty.hooks.seeks_shore && (view.terrain.bright_outside() || rng.below(2) != 0) {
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
        if mob.ty.hooks.seeks_shore {
            // Look for a bank while still at the surface. Once on the bed it
            // cannot spot a high bank or start a swim towards a dry target.
            if view.terrain.bright_outside() || open(view, BlockPos::new(at.x, at.y + 1, at.z)) {
                return points;
            }
            points.extend(nearby_bank(view, at));
            return points;
        }
        for attempt in 0..20 {
            if attempt == 10 && (!self.retry_dry || !points.is_empty()) {
                break;
            }
            let pos = BlockPos::new(
                at.x + rng.between(-far, far) as i32,
                at.y + rng.between(-deep, deep) as i32,
                at.z + rng.between(-far, far) as i32,
            );
            if self.dives && attempt == 9 && view.loaded(pos) {
                points.push(pos);
                break;
            }
            if pos != at && open(view, pos) {
                points.push(pos);
                if self.first {
                    break;
                }
            }
        }
        points
    }

    fn step_height(&self) -> f64 {
        self.ground.step_height
    }

    fn sees(&self, terrain: &dyn Terrain, mob: &Mob, node: BlockPos) -> bool {
        if !(self.amphibious || self.dives) || mob.travel_fluid(terrain) != Some(TravelFluid::Water)
        {
            return false;
        }
        let to = self.waypoint(terrain, mob, node);
        (0..=6).all(|step| {
            let at = [0, 1, 2].map(|i| mob.pos[i] + (to[i] - mob.pos[i]) * f64::from(step) / 6.0);
            terrain.block(block_at(at)).data().fluid.is_water()
        })
    }

    #[cfg(test)]
    fn ground(&self) -> Option<&Ground> {
        self.amphibious.then_some(self.ground)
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
        mob.vel[1] += self.lift;
        // A fish builds up to cruising speed over several strokes.
        let update = mob.goal_update();
        let stroke = &mut mob.goals.0[2];
        let Some(step) = step else {
            *stroke = 0;
            return false;
        };
        // The first swim starts moving one tick after the route appears.
        // Larvae use half strokes until their regular swimming goal takes over.
        if self.early_stroll && mob.ticks == 2 && *stroke == 0 {
            return false;
        }
        if self.growth == Growth::Larva {
            if *stroke == 0 && mob.ticks <= 3 {
                *stroke = 1;
            } else if *stroke != 1 || (update && rng.below(self.stroll) == 0) {
                *stroke = 255;
            }
        } else {
            *stroke += (255 - *stroke).div_ceil(8);
        }
        let power = f64::from(*stroke) / 255.;
        let [x, y, z] = std::array::from_fn(|i| step.point[i] - mob.pos[i]);
        let horizontal = x.hypot(z);
        let distance = horizontal.hypot(y);
        if distance < 0.05 {
            return false;
        }
        let larva = self.growth == Growth::Larva;
        let curves = self.amphibious || larva;
        let [turn, tilt] = if curves { [10.0, 5.0] } else { [45.0, 10.0] };
        mob.yaw = approach_angle(mob.yaw, heading(x, z), turn);
        mob.head_yaw = mob.yaw;
        let nose = approach_angle(mob.pitch, -y.atan2(horizontal).to_degrees() as f32, tilt);
        if !self.level {
            mob.pitch = nose;
        }
        let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
        // These push wherever they point, which takes them round in a curve.
        let (thrust, [rise, along]) = if curves {
            let (sin, cos) = f64::from(-nose).to_radians().sin_cos();
            let thrust = match (larva, *stroke) {
                (false, _) => self.stroke,
                (true, 1) => 0.005,
                (true, _) => 0.010,
            };
            (thrust, [sin, cos])
        } else {
            (0.014 * power, [y / distance, horizontal / distance])
        };
        let thrust = step.speed * thrust;
        mob.vel[0] -= sin * thrust * along;
        mob.vel[2] += cos * thrust * along;
        mob.vel[1] += thrust * rise;
        false
    }

    pub fn drift(
        &self,
        terrain: &dyn Terrain,
        mob: &mut Mob,
        rng: &mut Rng,
        from: [f64; 3],
        target: Option<&Target>,
    ) {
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
            if fleeing && let Some(target) = target {
                // Each stroke aims away from the attacker using the separation
                // before travel. Level off if that would carry us out of water.
                let delta = [0, 1, 2].map(|i| from[i] - target.feet[i]);
                let [dx, dy, dz] = delta;
                let distance = dx.hypot(dz).hypot(dy);
                let power = (20. - distance.clamp(5., 10.)) * 0.01;
                // A distant attacker can move away between strokes. Keep
                // the squid's one block per tick speed limit.
                mob.vel = delta.map(|d| d * power.min(distance.recip()));
                let ahead = [0, 1, 2].map(|i| from[i] + delta[i]);
                if !terrain.block(block_at(ahead)).data().fluid.is_water() {
                    mob.vel[1] = 0.;
                }
            } else if mob.no_ai {
                mob.vel = [0.; 3];
            } else {
                let (sin, cos) = f64::from(mob.yaw).to_radians().sin_cos();
                let pitch = f64::from(mob.pitch).to_radians();
                mob.vel = [-sin * 0.19, -0.19 * pitch.sin(), cos * 0.19];
            }
        } else if remaining < glide {
            mob.vel = mob.vel.map(|v| v * 0.9);
        }
    }
}
