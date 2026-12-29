//! Track geometry and velocity. The standard cart projects its position onto a
//! single segment per tick. The experiment spends the remaining distance on
//! successive segments and records their endpoints for the client.
use super::{Cart, Kind};
use crate::{
    block::{DirectionExt, rails, relative},
    entity::{
        current::Immersion,
        mob::block_at,
        physics::{self, Terrain},
    },
};
use glowberry_data::{Aabb, BlockState, block, property::POWERED};
use glowberry_protocol::packets::{block::BlockPos, play::CartStep};
use smallvec::SmallVec;

const GRADE: f64 = 1. / 128.;
const EDGE: f64 = 1e-5_f32 as f64;

#[derive(Default)]
pub struct Passage {
    pub activator: Option<bool>,
    pub detectors: SmallVec<[BlockPos; 2]>,
    pub impact: bool,
    pub landed: f64,
    pub contacts: u8,
    pub off_rail: bool,
    /// How high it stood as it set off along a rail. On a slope that is the
    /// top of it.
    pub tread: Option<f64>,
    pub splashed: bool,
    /// The game event of the stride it ended.
    pub stride: Option<u16>,
}

struct Track {
    at: BlockPos,
    state: BlockState,
    ends: [[f64; 3]; 2],
}

impl Track {
    fn under(world: &dyn Terrain, pos: [f64; 3], height: f64) -> Option<Self> {
        let here = block_at(pos);
        let below = BlockPos::new(here.x, here.y - 1, here.z);
        let at = if rails::is_rail(world.block(below)) {
            below
        } else {
            here
        };
        let state = world.block(at);
        if !rails::is_rail(state) {
            return None;
        }
        let ends = rails::ends(state).map(|side| {
            let [dx, _, dz] = side.step();
            [
                f64::from(at.x) + 0.5 * f64::from(dx + 1),
                f64::from(at.y) + height + f64::from(u8::from(rails::rise(state) == Some(side))),
                f64::from(at.z) + 0.5 * f64::from(dz + 1),
            ]
        });
        Some(Self { at, state, ends })
    }

    fn project(&self, p: [f64; 3]) -> [f64; 3] {
        let [a, b] = self.ends;
        let dx = b[0] - a[0];
        let dz = b[2] - a[2];
        let t = ((p[0] - a[0]) * dx + (p[2] - a[2]) * dz) / (dx * dx + dz * dz);
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
    }

    /// Index the exit by the sign of the velocity along the chord.
    fn exit(&self, velocity: [f64; 3]) -> usize {
        let [a, b] = self.ends;
        usize::from((b[0] - a[0]) * velocity[0] + (b[2] - a[2]) * velocity[2] >= 0.)
    }

    fn leg(&self, exit: usize, from: [f64; 3]) -> Option<Leg> {
        let mut to = self.ends[exit];
        let outward = rails::ends(self.state)[exit].step();
        for axis in [0, 2] {
            to[axis] += EDGE * f64::from(outward[axis]);
        }
        let [x, z] = [0, 2].map(|i| to[i] - from[i]);
        let length = x.hypot(z);
        (length >= 1e-9).then(|| Leg {
            to,
            length,
            dir: [x / length, z / length],
            rise: to[1] - self.ends[1 - exit][1],
        })
    }

    fn visit(&self, path: &mut Passage) {
        if self.state.block() == block::ACTIVATOR_RAIL.block() {
            path.activator = self.state.get(POWERED);
        }
        if self.state.block() == block::DETECTOR_RAIL.block() {
            path.detectors.push(self.at);
        }
    }

    fn power(&self) -> Option<bool> {
        (self.state.block() == block::POWERED_RAIL.block())
            .then(|| self.state.get(POWERED).unwrap())
    }

    /// Fired from rest against stone, the kick is 0.02 on the standard
    /// course and 0.2 on the experimental one. Glass gives neither.
    fn launch(&self, world: &dyn Terrain, dir: [f64; 2], kick: f64) -> f64 {
        for side in rails::ends(self.state) {
            if world
                .block(relative(self.at, side))
                .data()
                .conducts_redstone()
            {
                let [x, _, z] = side.step();
                return -kick * (dir[0] * f64::from(x) + dir[1] * f64::from(z));
            }
        }
        0.
    }
}

struct Leg {
    to: [f64; 3],
    dir: [f64; 2],
    length: f64,
    rise: f64,
}

struct Course<'a> {
    terrain: &'a dyn Terrain,
    obstacles: &'a [Aabb],
    cap: f64,
    drag: f64,
    grade: f64,
}

impl Course<'_> {
    /// On a slope the high end determines clearance, even on the way down.
    fn sweep(
        &self,
        mut bounds: Aabb,
        track: &Track,
        delta: [f64; 2],
        path: &mut Passage,
    ) -> [f64; 2] {
        let [a, b] = track.ends;
        if a[1] != b[1] {
            bounds.min[1] = a[1].max(b[1]);
            bounds.max[1] = bounds.min[1] + 0.7;
        }
        let moved = physics::collide(self.terrain, &bounds, [delta[0], 0., delta[1]]);
        let free = [moved.delta[0], moved.delta[2]];
        let actual =
            [0, 2].map(|axis| physics::clip(self.obstacles, &bounds, axis, moved.delta[axis]));
        path.contacts += u8::from(free != actual);
        path.impact |= actual != delta;
        actual
    }
}

fn brake(speed: f64) -> f64 {
    if speed.abs() < 0.03 { 0. } else { speed * 0.5 }
}

fn boost(track: &Track, world: &dyn Terrain, dir: [f64; 2], speed: f64, kick: f64) -> f64 {
    if speed.abs() > 0.01 {
        speed + speed.signum() * 0.06
    } else {
        let launch = track.launch(world, dir, kick);
        if launch == 0. { speed } else { launch }
    }
}

fn horizontal(v: [f64; 3]) -> f64 {
    v[0].hypot(v[2])
}

impl Cart {
    fn drag(&self, occupied: bool, improved: bool) -> f64 {
        if self.kind.storage().is_some() {
            return f64::from(0.98_f32 + f32::from(15 - self.signal().min(15)) * 0.001);
        }
        if occupied {
            0.997
        } else if improved {
            0.975
        } else {
            0.96
        }
    }

    fn engine(&mut self, speed: f64, dir: [f64; 2], vertical: f64) -> f64 {
        if self.kind != Kind::Furnace {
            return speed;
        }
        let force = horizontal(self.push).hypot(self.push[1]);
        if force < 1e-4 {
            return speed * 0.98;
        }
        if speed.abs() > 0.0001 {
            // Redirect the thrust without losing its length on each tick.
            let scale = force / speed.hypot(vertical);
            self.push = [
                dir[0] * speed * scale,
                vertical * scale,
                dir[1] * speed * scale,
            ];
        }
        0.8 * speed + self.push[0] * dir[0] + self.push[2] * dir[1]
    }

    fn step(&mut self, start: [f64; 3], cap: f64) {
        let weight = (0..3)
            .map(|i| (self.pos[i] - start[i]).powi(2))
            .sum::<f64>()
            .sqrt();
        let last = self.steps.last().map_or(self.sync.velocity, |s| s.velocity);
        if weight > 1e-7 || self.velocity == [0.; 3] && last != [0.; 3] {
            self.steps.push(CartStep {
                position: self.pos,
                velocity: self.velocity,
                rotation: self.rotation,
                weight: if weight > 1e-7 {
                    weight.min(cap) as f32
                } else {
                    1.
                },
            });
        }
    }

    pub fn advance(
        &mut self,
        world: &dyn Terrain,
        limit: Option<f64>,
        occupied: bool,
        push: Option<[f64; 2]>,
        obstacles: &[Aabb],
    ) -> Passage {
        let before = Immersion::of(world, self.bounds());
        // Water starts limiting speed and gravity after the first move.
        let water = !self.first && before.water().is_some();
        let lava = before.lava().is_some();
        if lava {
            self.fall *= 0.5;
        }
        let from = self.pos;
        let mut path = self.travel(world, limit, occupied, push, obstacles, water);
        let grip = f64::from(physics::grip(world, self.pos, || {
            physics::footing(world, &self.bounds(), None, physics::REACH)
        }));
        self.velocity[0] *= grip;
        self.velocity[2] *= grip;
        // The blocks it ends up in act on it a second time.
        let slid = self.touch(world);
        let around = Immersion::of(world, self.bounds());
        around.carry(&mut self.velocity);
        let delta = std::array::from_fn(|axis| self.pos[axis] - from[axis]);
        // Over the lip of a slope there is nothing under it for a tick.
        let grounded = path.tread.map_or(self.on_ground, |y| {
            let under = block_at([self.pos[0], y - 1., self.pos[2]]);
            !world.block(under).data().is_air()
        });
        path.stride = self.stride.travel(delta, grounded, water);
        path.splashed = self.soaked.enters(around.water().is_some());
        if lava {
            // A cart already in lava loses far more of its fall than a boat.
            self.fall *= 0.25;
        }
        if around.lava().is_some() {
            self.fall *= 0.5;
        }
        if slid {
            self.fall = from[1] - self.pos[1];
        }
        // Unlike a mob, it can drop clean through water without a splash.
        if self.fall > 0. && Immersion::touches_water(world, self.bounds()) {
            self.fall = 0.;
        }
        path
    }

    /// A cart only feels the blocks it stops in, not those on the way. Returns
    /// whether it slid down honey.
    fn touch(&mut self, world: &dyn Terrain) -> bool {
        let bounds = self.bounds();
        let contact = physics::BlockContact::apply(
            world,
            bounds,
            [[0.; 3]; 2],
            self.on_ground,
            &mut self.velocity,
        );
        self.snare = contact.snare;
        if self.snare != physics::Snare::Free {
            self.fall = 0.;
        }
        contact.slid
    }

    fn travel(
        &mut self,
        world: &dyn Terrain,
        limit: Option<f64>,
        occupied: bool,
        push: Option<[f64; 2]>,
        obstacles: &[Aabb],
        water: bool,
    ) -> Passage {
        let improved = limit.is_some();
        let cap = limit.unwrap_or(0.4)
            * if self.kind == Kind::Furnace { 0.5 } else { 1. }
            * if water { 0.5 } else { 1. };
        if !self.cargo.saved.no_gravity {
            self.velocity[1] -= if water { 0.005 } else { 0.04 };
        }
        let first = std::mem::take(&mut self.first);
        let height = if improved { 0.1 } else { 0.0625 };
        let Some(track) = Track::under(world, self.pos, height) else {
            return self.free_move(world, cap, improved, water);
        };
        self.on_ground = false;
        self.fall = 0.;
        let mut path = Passage {
            tread: Some(track.ends[0][1].max(track.ends[1][1]).floor()),
            ..Passage::default()
        };
        track.visit(&mut path);
        let loaded = occupied && !(improved && path.activator == Some(true));
        let course = Course {
            terrain: world,
            obstacles,
            cap,
            drag: self.drag(loaded, improved) * if water { 0.95 } else { 1. },
            grade: if water { GRADE * 0.2 } else { GRADE },
        };
        if improved && first {
            let start = self.pos;
            self.pos = track.project(start);
            self.step(start, cap);
        }
        if let Some([x, z]) = push {
            self.velocity[0] += x;
            self.velocity[2] += z;
        }
        if improved {
            self.follow(course, track, &mut path);
        } else {
            self.coast(course, track, &mut path, occupied);
        }
        path
    }

    fn free_move(&mut self, world: &dyn Terrain, cap: f64, improved: bool, water: bool) -> Passage {
        let start = self.pos;
        for i in [0, 2] {
            self.velocity[i] = self.velocity[i].clamp(-cap, cap);
        }
        if self.on_ground {
            self.velocity = self.velocity.map(|v| v * 0.5);
        }
        let wanted = self.snare.take_move(&mut self.velocity);
        let down = wanted[1];
        let moved = physics::collide_body(world, &self.bounds(), wanted, self.fall, false);
        self.on_ground = moved.landed(down);
        let mut path = Passage {
            off_rail: true,
            impact: moved.collided[0] || moved.collided[2],
            ..Passage::default()
        };
        // A standard landing tests the distance from the previous tick.
        // Experimental traces count the descent once more, including touchdown.
        let descent = (-moved.delta[1]).max(0.);
        if water {
            self.fall = 0.;
        } else {
            if improved {
                self.fall += descent;
            }
            if self.on_ground {
                path.landed = std::mem::take(&mut self.fall);
            } else {
                self.fall += descent;
            }
        }
        moved.apply_to(&mut self.pos, wanted);
        for i in 0..3 {
            if moved.collided[i] {
                self.velocity[i] = 0.;
            }
        }
        let bounds = self.bounds();
        let drag = f64::from(0.95_f32);
        if self.on_ground {
            let falls = [if water { 0.005 } else { 0.04 }, drag];
            physics::touch_down(world, &bounds, moved.delta, down, falls, &mut self.velocity);
        }
        if self.touch(world) {
            self.fall = descent;
        }
        if self.snare == physics::Snare::Powder {
            path.landed = 0.;
        }
        if !self.on_ground {
            self.velocity = self.velocity.map(|v| v * drag);
        }
        if improved {
            self.step(start, cap);
        } else {
            self.turn(start);
        }
        path
    }

    /// Standard carts lie level and point the way they went, either end first.
    fn turn(&mut self, start: [f64; 3]) {
        self.rotation[1] = 0.;
        let [x, z] = [0, 2].map(|i| start[i] - self.pos[i]);
        if x * x + z * z > 0.001 {
            let mut yaw = z.atan2(x).to_degrees() as f32;
            if self.flipped {
                yaw += 180.;
            }
            // Keep the same end in front around bends. Only a near reversal
            // changes ends, including a turn of +170 degrees but excluding -170.
            if (170.0..190.0).contains(&(yaw - self.rotation[0]).rem_euclid(360.)) {
                self.flipped = !self.flipped;
                yaw += 180.;
            }
            self.rotation[0] = yaw % 360.;
        }
    }

    /// Standard motion has two different speeds. The displacement is capped
    /// per axis, while the momentum carried out of a bend can be much higher.
    fn coast(&mut self, course: Course<'_>, track: Track, path: &mut Passage, occupied: bool) {
        let start = self.pos;
        let origin = track.project(start);
        let mut incoming = self.velocity;
        if let Some(up) = rails::rise(track.state) {
            for i in [0, 2] {
                incoming[i] -= course.grade * f64::from(up.step()[i]);
            }
        }
        let power = track.power();
        let momentum = horizontal(incoming).min(2.);
        let speed = if power == Some(false) {
            brake(momentum)
        } else {
            momentum
        };
        let exit = track.exit(incoming);
        let [x, z] = [0, 2].map(|i| track.ends[exit][i] - track.ends[1 - exit][i]);
        let dir = [x, z].map(|v| v / x.hypot(z));
        let distance = speed * if occupied { 0.75 } else { 1. };
        let [x, z] = dir.map(|v| (v * distance).clamp(-course.cap, course.cap));
        let caught = std::mem::take(&mut self.snare);
        let [x, _, z] = caught.scale([x, 0., z]);
        let wanted = [x, z];
        self.pos = origin;
        let [dx, dz] = course.sweep(self.bounds(), &track, wanted, path);
        self.pos = [
            origin[0] + dx,
            track.ends[0][1].max(track.ends[1][1]),
            origin[2] + dz,
        ];
        // Across the low end of a slope the next rail can be two blocks
        // below the height used for clearance. Look from the exit there.
        if track.ends[exit][1] < self.pos[1]
            && (self.pos[0].floor() != f64::from(track.at.x)
                || self.pos[2].floor() != f64::from(track.at.z))
        {
            self.pos[1] = track.ends[exit][1];
        }
        let mut forward = dir;
        let mut drop = 0.;
        if let Some(next) = Track::under(course.terrain, self.pos, 0.0625) {
            self.pos[1] = next.project(self.pos)[1];
            drop = origin[1] - self.pos[1];
            if next.at != track.at {
                forward = [
                    f64::from(next.at.x - track.at.x),
                    f64::from(next.at.z - track.at.z),
                ];
            }
        } else {
            // Leaving the rail loses its height offset without a downhill boost.
            self.pos[1] = track.ends[exit][1].floor();
        }
        self.turn(start);
        if caught != physics::Snare::Free {
            self.velocity = [0.; 3];
            return;
        }
        let rolling = if path.impact { 0. } else { speed };
        let mut out = self.engine(rolling, dir, incoming[1]) * course.drag + drop * 0.05;
        if power == Some(true) {
            out = boost(&track, course.terrain, forward, out, 0.02);
        }
        self.velocity = [out * forward[0], 0., out * forward[1]];
    }

    /// Experimental packets describe a polyline. The cart is done when its
    /// travelled distance reaches its current speed, even if that speed
    /// changed halfway round a bend.
    fn follow(&mut self, course: Course<'_>, mut track: Track, path: &mut Passage) {
        // The web limits travel along the rail, while the cart keeps its speed.
        let caught = std::mem::take(&mut self.snare);
        let mut travelled = 0.;
        let mut forces = Traction::new(&course);
        // The largest speed rule covers fewer than 72 half-diagonals.
        for _ in 0..80 {
            let exit = track.exit(self.velocity);
            let Some(mut leg) = track.leg(exit, self.pos) else {
                break;
            };
            let speed = forces.speed(self, &course, &track, &leg);
            if speed < 0. {
                let Some(reverse) = track.leg(1 - exit, self.pos) else {
                    break;
                };
                leg = reverse;
            }
            let speed = speed.abs();
            let reach = caught.scale([speed, 0., 0.])[0];
            let distance = (reach - travelled).min(leg.length);
            if distance < 1e-7 {
                let moving = horizontal(self.velocity) > 0.;
                self.velocity = [0.; 3];
                if moving {
                    self.step(self.pos, course.cap);
                }
                break;
            }
            let from = self.pos;
            let wanted = leg.dir.map(|v| v * distance);
            let [x, z] = course.sweep(self.bounds(), &track, wanted, path);
            if x.hypot(z) < 1e-7 {
                self.velocity = [0.; 3];
                self.step(from, course.cap);
                break;
            }
            self.pos = if distance == leg.length && !path.impact {
                leg.to
            } else {
                [from[0] + x, from[1] + leg.rise * distance, from[2] + z]
            };
            self.face(&leg, speed);
            self.step(from, course.cap);
            travelled += distance;
            if reach - travelled < 1e-7 {
                break;
            }
            let Some(next) = Track::under(course.terrain, self.pos, 0.1) else {
                break;
            };
            track = next;
            track.visit(path);
        }
    }

    fn face(&mut self, leg: &Leg, speed: f64) {
        let [x, z] = leg.dir;
        self.velocity = [x * speed, leg.rise * speed, z * speed];
        let mut yaw = (-z.atan2(x).to_degrees()) as f32;
        self.flipped = (yaw - self.rotation[0] + 90.).rem_euclid(360.) >= 180.;
        if self.flipped {
            yaw += 180.;
        }
        self.rotation = [
            yaw.rem_euclid(360.),
            (if self.flipped { 45. } else { -45. }) * leg.rise as f32,
        ];
    }
}

/// Contributions to one tick of motion. Crossing more rails can introduce
/// another kind of force, but never multiplies a force by the rail count.
struct Traction {
    grade: f64,
    drag: Option<f64>,
    can_brake: bool,
    can_boost: bool,
}

impl Traction {
    fn new(course: &Course<'_>) -> Self {
        Self {
            grade: course.grade,
            drag: Some(course.drag),
            can_brake: true,
            can_boost: true,
        }
    }

    fn speed(&mut self, cart: &mut Cart, course: &Course<'_>, track: &Track, leg: &Leg) -> f64 {
        let mut speed = horizontal(cart.velocity);
        if leg.rise != 0. {
            speed -= leg.rise * std::mem::take(&mut self.grade);
        }
        let power = track.power();
        if self.can_brake && power == Some(false) && speed != 0. {
            self.can_brake = false;
            speed = brake(speed);
        }
        if let Some(drag) = self.drag.take() {
            speed = (cart.engine(speed, leg.dir, 0.) * drag).clamp(-course.cap, course.cap);
        }
        if self.can_boost && power == Some(true) {
            let out = boost(track, course.terrain, leg.dir, speed, 0.2);
            self.can_boost = out == speed;
            return out;
        }
        speed
    }
}
