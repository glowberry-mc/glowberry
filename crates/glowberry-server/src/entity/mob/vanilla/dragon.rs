//! The ender dragon: what it means to do next, how it flies there and where
//! the parts of its body are. `game/mobs/dragon.rs` acts on the world for it.

use super::*;
use glowberry_protocol::packets::play::{self, EntityPose};
use glowberry_terrain::random::{Legacy, Rng as _};
use hostile::{Despawn, Hostile, PlayerTargeting};

mod routes;
pub use routes::Waypoints;

pub const NAME: &str = "minecraft:ender_dragon";

/// How many parts its body has. Their ids follow its own.
pub const PARTS: usize = 8;
/// Width and height of each part: head, neck, body, three of tail, two wings.
const SIZES: [(f64, f64); PARTS] = [
    (1., 1.),
    (3., 3.),
    (5., 3.),
    (2., 2.),
    (2., 2.),
    (2., 2.),
    (4., 2.),
    (4., 2.),
];
pub const HEAD: usize = 0;
pub const NECK: usize = 1;
pub const BODY: usize = 2;
pub const WINGS: std::ops::Range<usize> = 6..8;

/// How much of its way back its tail follows.
const TRAIL: usize = 18;

/// What it is up to, numbered as it is saved and shown to clients.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Phase {
    Circling,
    Strafing,
    /// Coming round to line up with the fountain.
    Approaching,
    Landing,
    Leaving,
    Breathing,
    /// Looking about for somebody from its perch.
    Watching,
    Roaring,
    Charging,
    Dying,
    Hovering,
}

impl Phase {
    pub fn from_id(id: i32) -> Option<Self> {
        use Phase::*;
        [
            Circling,
            Strafing,
            Approaching,
            Landing,
            Leaving,
            Breathing,
            Watching,
            Roaring,
            Charging,
            Dying,
            Hovering,
        ]
        .get(usize::try_from(id).ok()?)
        .copied()
    }

    /// Whether it has settled: nothing pushes it and arrows bounce off.
    pub fn perched(self) -> bool {
        matches!(self, Self::Breathing | Self::Watching | Self::Roaring)
    }

    /// Whether its wings are folded.
    pub fn sitting(self) -> bool {
        self.perched() || self == Self::Hovering
    }

    /// The most it climbs or dives for each block forward.
    fn steepest(self) -> f64 {
        match self {
            Self::Hovering => 1.,
            Self::Landing => 1.5,
            Self::Charging | Self::Dying => 3.,
            _ => 0.6,
        }
    }
}

/// Somebody it could go for.
#[derive(Clone, Copy, Debug)]
pub struct Quarry {
    pub id: i32,
    pub pos: [f64; 3],
}

/// What it knows of the world as it makes up its mind.
pub struct Scene<'a> {
    pub crystals: u32,
    pub points: &'a Waypoints,
    /// The top of the fountain's pillar, where it lands.
    pub perch: [f64; 3],
    /// Everybody it could go for.
    pub players: &'a [Quarry],
    /// Whether it can see the one it is after.
    pub sight: bool,
}

impl Scene<'_> {
    fn nearest(&self, pos: [f64; 3], range: f64) -> Option<Quarry> {
        self.players
            .iter()
            .map(|quarry| (distance_squared(quarry.pos, pos), *quarry))
            .filter(|(far, _)| *far < range * range)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, quarry)| quarry)
    }
}

/// What it does besides flying.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    /// Spit a fireball at whoever has this id.
    Spit(i32),
    Breathe,
    /// It has reached the place where it dies.
    Expire,
}

/// Where its body is and how it moves.
#[derive(Clone, Copy, Debug)]
pub struct Pose {
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub yaw: f32,
    pub head_yaw: f32,
}

#[derive(Clone)]
pub struct Dragon {
    pub phase: Phase,
    /// Ticks since its health ran out.
    pub fading: i32,
    /// Damage taken while sitting, until that drives it off.
    pub grievance: f32,
    pub spin: f32,
    wing_cycle: f32,
    flap_due: bool,
    /// Its height and heading over the last ticks, newest first from `newest`.
    trail: [(f32, f32); TRAIL],
    newest: u8,
    /// Something it can't break was in its way.
    pub blocked: bool,
    /// The bottom of its head, for aiming.
    head: [f64; 3],
    pub target: Option<[f64; 3]>,
    /// The rest of the way, the next waypoint last. `None` before it picks one.
    route: Option<Vec<[i32; 3]>>,
    points: Option<Waypoints>,
    /// Ticks into the phase, how good a shot it has while strafing, or how long
    /// it has been close in a charge.
    count: i32,
    /// Breaths since it landed.
    breaths: u8,
    /// Which way round it goes, circling and strafing.
    clockwise: [bool; 2],
    /// Who it is strafing.
    pub prey: i32,
    /// The crystal that heals it and the cloud at its mouth, or zero.
    pub crystal: i32,
    pub cloud: i32,
    /// Where the parts of its body are.
    boxes: [Aabb; PARTS],
    /// Seeded on its first turn.
    pub dice: Option<Legacy>,
}

impl Default for Dragon {
    fn default() -> Self {
        Self {
            phase: Phase::Hovering,
            fading: 0,
            grievance: 0.,
            spin: 0.,
            wing_cycle: 0.,
            flap_due: false,
            trail: [(f32::NAN, 0.); TRAIL],
            newest: 0,
            blocked: false,
            head: [0.; 3],
            target: None,
            route: None,
            points: None,
            count: 0,
            breaths: 0,
            clockwise: [false; 2],
            prey: 0,
            crystal: 0,
            cloud: 0,
            boxes: [Aabb {
                min: [0.; 3],
                max: [0.; 3],
            }; PARTS],
            dice: None,
        }
    }
}

impl Dragon {
    /// Hovering or perched, the wings beat once in ten turns. In flight
    /// climbing quickens the beat and forward motion slows it.
    pub fn wingbeat(&mut self, [x, y, z]: [f64; 3]) -> bool {
        let advance = if self.phase.sitting() {
            0.1
        } else {
            let lift = if self.blocked { 0.1 } else { 0.2 };
            (lift * y.exp2() / (1. + 10. * (x * x + z * z).sqrt())) as f32
        };
        let before = self.wing_cycle;
        self.wing_cycle = (before + advance).fract();
        // The event comes on the turn after the rising wing crosses
        // -0.3 on its cosine wave, about 70.15% through the cycle.
        const BEAT: f32 = 0.701_506_7;
        std::mem::replace(
            &mut self.flap_due,
            before < BEAT && before + advance >= BEAT,
        )
    }

    pub fn enter(&mut self, phase: Phase) {
        if self.phase == phase {
            return;
        }
        self.phase = phase;
        self.target = None;
        self.route = None;
        self.count = 0;
        self.prey = 0;
        match phase {
            Phase::Landing => self.breaths = 0,
            Phase::Breathing => self.breaths += 1,
            _ => {}
        }
    }

    /// Seeds its dice if it is new.
    pub fn wake(&mut self, seed: impl FnOnce() -> i64) {
        self.dice.get_or_insert_with(|| Legacy::new(seed()));
    }

    fn roll(&mut self, sides: i32) -> i32 {
        self.dice.as_mut().unwrap().next_int_below(sides)
    }

    pub fn boxes(&self) -> &[Aabb; PARTS] {
        &self.boxes
    }

    /// The bottom of its head.
    pub fn head(&self) -> [f64; 3] {
        self.head
    }

    /// Brings the parts of its body to where it is now.
    pub fn arrange(&mut self, pose: &Pose) {
        self.boxes = self.parts(pose);
        let Aabb { min, max } = self.boxes[HEAD];
        self.head = [(min[0] + max[0]) / 2., min[1], (min[2] + max[2]) / 2.];
    }

    /// The waypoints, fitted to the ground the first time it needs them.
    pub fn waypoints(&mut self, ground: impl Fn(i32, i32) -> i32) -> Waypoints {
        *self.points.get_or_insert_with(|| Waypoints::over(ground))
    }

    /// Goes after somebody with its fireballs.
    pub fn strafe(&mut self, prey: Quarry, pos: [f64; 3], points: &Waypoints, crystals: u32) {
        self.enter(Phase::Strafing);
        self.prey = prey.id;
        let from = points.nearest(pos, crystals);
        let to = points.nearest(prey.pos, crystals);
        let mut route = points.route(from, to, crystals).unwrap_or_default();
        route.push(above(prey.pos, pos).map(|v| v.floor() as i32));
        self.route = Some(route);
        self.set_off();
    }

    /// Takes the way to a waypoint and starts on it.
    fn head_for(&mut self, pos: [f64; 3], scene: &Scene, to: usize) {
        let from = scene.points.nearest(pos, scene.crystals);
        self.route = scene.points.route(from, to, scene.crystals);
        self.set_off();
    }

    fn set_off(&mut self) {
        if let Some(route) = &mut self.route {
            route.reverse();
        }
        self.next_waypoint();
    }

    fn next_waypoint(&mut self) {
        if let Some([x, y, z]) = self.route.as_mut().and_then(Vec::pop) {
            let lift = f64::from(self.dice.as_mut().unwrap().next_float() * 20.);
            self.target = Some([x.into(), f64::from(y) + lift, z.into()]);
        }
    }

    fn arrived(&self, pos: [f64; 3]) -> bool {
        self.blocked
            || self.target.is_none_or(|target| {
                !(10. * 10.0..=150. * 150.).contains(&distance_squared(target, pos))
            })
    }

    /// Moves a step on round the island, or cuts across it now and then.
    fn go_round(&mut self, pos: [f64; 3], scene: &Scene) {
        let strafing = self.phase == Phase::Strafing;
        let mut step = scene.points.nearest(pos, scene.crystals) as i32;
        let turn = self.roll(8) == 0;
        let clockwise = &mut self.clockwise[usize::from(strafing)];
        if turn {
            *clockwise = !*clockwise;
            step += 6;
        }
        step += if *clockwise { 1 } else { -1 };
        let to = if scene.crystals > 0 {
            step.rem_euclid(12)
        } else if strafing {
            12 + ((step - 12) & 7)
        } else {
            // Twelve steps over eight waypoints, and one too many.
            12 + (((step - 1).rem_euclid(12) + 1) as f32 * 2. / 3.).round() as i32
        };
        self.head_for(pos, scene, to as usize);
    }

    /// The first phase change gets a turn straight away. If that turn changes
    /// phase again, it still steers this tick.
    pub fn think(&mut self, pose: &mut Pose, scene: &Scene) -> (Option<Act>, Phase) {
        let before = self.phase;
        let act = self.follow_phase(pose, scene);
        let steering = self.phase;
        let act = if steering == before {
            act
        } else {
            self.follow_phase(pose, scene).or(act)
        };
        (act, steering)
    }

    fn finish_approach(&mut self, scene: &Scene) {
        self.enter(Phase::Landing);
        // The last approach waypoint is above the fountain. Landing replaces
        // it with the perch itself on its first turn.
        let lift = self.dice.as_mut().unwrap().next_float() * 20.;
        let [x, y, z] = scene.perch.map(f64::floor);
        self.target = Some([x, f64::from(y as f32 + lift), z]);
    }

    fn follow_phase(&mut self, pose: &mut Pose, scene: &Scene) -> Option<Act> {
        let pos = pose.pos;
        match self.phase {
            Phase::Circling if self.arrived(pos) => self.circle(pos, scene),
            Phase::Strafing => return self.take_aim(pose, scene),
            Phase::Approaching if self.arrived(pos) => match &self.route {
                Some(route) if route.is_empty() => self.finish_approach(scene),
                Some(_) => self.next_waypoint(),
                None => {
                    // It comes in from the far side of whoever is about.
                    let side = match scene.nearest(scene.perch, f64::INFINITY) {
                        Some(Quarry { pos: [x, _, z], .. }) => {
                            let far = x.hypot(z).max(1e-5);
                            [-40. * x / far, 105., -40. * z / far]
                        }
                        None => [40., scene.perch[1], 0.],
                    };
                    let to = scene.points.nearest(side, scene.crystals);
                    self.head_for(pos, scene, to);
                    if self.route.is_none() {
                        self.finish_approach(scene);
                    }
                }
            },
            Phase::Circling | Phase::Approaching => {}
            Phase::Landing => {
                self.target = Some(scene.perch);
                if distance_squared(scene.perch, pos) < 1. {
                    self.enter(Phase::Watching);
                }
            }
            Phase::Leaving => {
                if self.route.is_none() {
                    // It heads the way it looks, which is down at the fountain
                    // when close to it.
                    let far = distance_squared(scene.perch, pos).sqrt() as f32;
                    let ahead = 40. * f64::from(45. / (far / 4.).max(1.)).to_radians().cos();
                    let [x, z] = facing(pose.head_yaw);
                    let to = scene
                        .points
                        .nearest([x * ahead, 105., z * ahead], scene.crystals);
                    let to = if scene.crystals > 0 {
                        to % 12
                    } else {
                        12 + (to - 12) % 8
                    };
                    self.head_for(pos, scene, to);
                } else {
                    let [x, y, z] = scene.perch;
                    if distance_squared([x, y + 0.5, z], pos) >= 10. * 10. {
                        self.enter(Phase::Circling);
                    }
                }
            }
            Phase::Watching => {
                self.count += 1;
                if let Some(prey) = scene.nearest(pos, 20.) {
                    if self.count > 25 {
                        self.enter(Phase::Roaring);
                    } else {
                        self.turn_to(pose, prey.pos);
                    }
                } else if self.count >= 100 {
                    match scene.nearest(pos, 150.) {
                        Some(prey) => {
                            self.enter(Phase::Charging);
                            self.target = Some(prey.pos);
                        }
                        None => self.enter(Phase::Leaving),
                    }
                }
            }
            Phase::Roaring => {
                self.count += 1;
                if self.count > 40 {
                    self.enter(Phase::Breathing);
                }
            }
            Phase::Breathing => {
                self.count += 1;
                if self.count == 10 {
                    return Some(Act::Breathe);
                }
                if self.count >= 200 {
                    self.enter(if self.breaths >= 4 {
                        Phase::Leaving
                    } else {
                        Phase::Watching
                    });
                }
            }
            Phase::Charging => {
                let Some(target) = self.target.filter(|_| self.count < 10) else {
                    self.enter(Phase::Circling);
                    return None;
                };
                self.count += i32::from(self.count > 0);
                self.count += i32::from(distance_squared(target, pos) < 10. * 10.);
            }
            Phase::Dying => {
                let target = *self.target.get_or_insert(scene.perch);
                if distance_squared(target, pos) < 10. * 10. {
                    return Some(Act::Expire);
                }
            }
            Phase::Hovering => {
                self.target.get_or_insert(pos);
            }
        }
        None
    }

    fn circle(&mut self, pos: [f64; 3], scene: &Scene) {
        if let Some(route) = &self.route {
            if !route.is_empty() {
                return self.next_waypoint();
            }
            let crystals = scene.crystals as i32;
            if self.roll(crystals + 3) == 0 {
                return self.enter(Phase::Approaching);
            }
            if let Some(prey) = scene.nearest(scene.perch, f64::INFINITY) {
                let far = distance_squared(prey.pos, scene.perch) / 512.;
                if self.roll(far as i32 + 2) == 0 || self.roll(crystals + 2) == 0 {
                    return self.strafe(prey, pos, scene.points, scene.crystals);
                }
            }
        }
        self.go_round(pos, scene);
    }

    fn take_aim(&mut self, pose: &Pose, scene: &Scene) -> Option<Act> {
        let pos = pose.pos;
        let Some(prey) = scene.players.iter().find(|q| q.id == self.prey) else {
            self.enter(Phase::Circling);
            return None;
        };
        let lost = self.route.as_ref().is_none_or(Vec::is_empty);
        if lost {
            self.target = Some(above(prey.pos, pos));
        }
        if self.arrived(pos) {
            if lost {
                self.go_round(pos, scene);
            } else {
                self.next_waypoint();
            }
        }
        if !scene.sight || distance_squared(prey.pos, pos) >= 64. * 64. {
            self.count = (self.count - 1).max(0);
            return None;
        }
        self.count += 1;
        if self.count < 5 || off_course(pose, prey.pos) + 0.5 >= 10. {
            return None;
        }
        let act = Act::Spit(prey.id);
        self.enter(Phase::Circling);
        Some(act)
    }

    /// Turns on its perch to face somebody.
    fn turn_to(&mut self, pose: &mut Pose, to: [f64; 3]) {
        if off_course(pose, to) + 0.5 <= 10. {
            return;
        }
        let away = [to[0] - self.head[0], to[2] - self.head[2]];
        self.spin = self.spin * 0.8 + course(pose.yaw, away, 100.) * agility(away);
        pose.yaw += self.spin;
    }

    /// Flies towards its target for a tick. It stays where it is without one.
    pub fn fly(&mut self, pose: &mut Pose, steering: Phase) {
        self.newest = (self.newest + TRAIL as u8 - 1) % TRAIL as u8;
        self.trail[usize::from(self.newest)] = (pose.pos[1] as f32, pose.yaw);
        let Some(target) = self.target else {
            return;
        };
        pose.yaw = wrap(pose.yaw);
        let to: [f64; 3] = std::array::from_fn(|i| target[i] - pose.pos[i]);
        let far = to[0].hypot(to[2]);
        let steepest = steering.steepest();
        let climb = if far > 0. {
            (to[1] / far).clamp(-steepest, steepest)
        } else {
            to[1]
        };
        pose.vel[1] += climb * 0.1;
        let [x, z] = facing(pose.yaw);
        let ahead = unit([x, pose.vel[1], z]);
        let aligned = ((dot(ahead, unit(to)) + 0.5) / 1.5).max(0.);
        let speed = [pose.vel[0], pose.vel[2]];
        // It swings round sharply to land.
        let quick = match steering {
            Phase::Landing => 1.,
            _ => agility(speed),
        };
        if far > 1e-5 {
            let turn = course(pose.yaw, [to[0], to[2]], 50.);
            self.spin = self.spin * 0.8 + turn * quick;
            pose.yaw += self.spin * 0.1;
        }
        let near = 2. / (dot(to, to) + 1.);
        let push = 0.06 * (aligned * near + (1. - near));
        let [x, z] = facing(pose.yaw);
        pose.vel[0] += x * push;
        pose.vel[2] += z * push;
        let slowed = if self.blocked { 0.8_f32 as f64 } else { 1. };
        for i in 0..3 {
            pose.pos[i] += pose.vel[i] * slowed;
        }
        // Going sideways costs it speed.
        let drag = 0.8 + 0.15 * (dot(unit(pose.vel), ahead) + 1.) / 2.;
        pose.vel[0] *= drag;
        pose.vel[1] *= 0.91;
        pose.vel[2] *= drag;
        pose.head_yaw = pose.yaw + wrap(pose.head_yaw - pose.yaw).clamp(-75., 75.);
    }

    /// Its height and heading as this many ticks ago began.
    fn past(&self, ticks: usize) -> (f64, f32) {
        let at = (usize::from(self.newest) + ticks) % TRAIL;
        // One that is new has always been where it is.
        let (y, yaw) = Some(self.trail[at])
            .filter(|(y, _)| !y.is_nan())
            .unwrap_or(self.trail[usize::from(self.newest)]);
        (y.into(), yaw)
    }

    /// The parts of its body, in the order of their ids.
    pub fn parts(&self, pose: &Pose) -> [Aabb; PARTS] {
        let bend = self.past(5);
        let tilt = ((bend.0 - self.past(10).0) * 10.).to_radians();
        let (sin_tilt, cos_tilt) = tilt.sin_cos();
        let [x, z] = facing(pose.yaw);
        let [neck_x, neck_z] = facing(pose.yaw - (self.spin * 0.01).to_degrees());
        let lift = if self.phase.sitting() {
            -1.
        } else {
            bend.0 - self.past(0).0
        };
        let along = |far: f64| {
            let flat = far * cos_tilt;
            [neck_x * flat, lift + sin_tilt * far, neck_z * flat]
        };
        let tail = |i: usize| {
            let past = self.past(12 + i * 2);
            let far = (i as f64 + 1.) * 2.;
            let [tail_x, tail_z] = facing(pose.yaw + wrap(past.1 - bend.1));
            [
                -(x * 1.5 + tail_x * far) * cos_tilt,
                past.0 - bend.0 - (far + 1.5) * sin_tilt + 1.5,
                -(z * 1.5 + tail_z * far) * cos_tilt,
            ]
        };
        let middles = [
            along(6.5),
            along(5.5),
            [x * 0.5, 0., z * 0.5],
            tail(0),
            tail(1),
            tail(2),
            [-z * 4.5, 2., x * 4.5],
            [z * 4.5, 2., -x * 4.5],
        ];
        std::array::from_fn(|part| {
            let (width, height) = SIZES[part];
            let at = std::array::from_fn(|i| pose.pos[i] + middles[part][i]);
            let [x, y, z]: [f64; 3] = at;
            Aabb {
                min: [x - width / 2., y, z - width / 2.],
                max: [x + width / 2., y + height, z + width / 2.],
            }
        })
    }
}

/// The way it faces, along x and z. It is modelled back to front.
pub fn facing(yaw: f32) -> [f64; 2] {
    let (sin, cos) = f64::from(yaw).to_radians().sin_cos();
    [sin, -cos]
}

fn wrap(degrees: f32) -> f32 {
    (degrees + 180.).rem_euclid(360.) - 180.
}

/// How far it has to turn to go this way, up to a limit.
fn course(yaw: f32, [x, z]: [f64; 2], limit: f32) -> f32 {
    let to = 180. - x.atan2(z).to_degrees() as f32;
    wrap(to - yaw).clamp(-limit, limit)
}

/// How quickly it turns at a speed, or towards something that far off.
fn agility([x, z]: [f64; 2]) -> f32 {
    let far = x.hypot(z) as f32 + 1.;
    0.7 / far.min(40.) / far
}

/// How many degrees off its course somebody is.
fn off_course(pose: &Pose, to: [f64; 3]) -> f64 {
    let [x, z] = facing(pose.yaw);
    let away = unit([to[0] - pose.pos[0], 0., to[2] - pose.pos[2]]);
    dot([x, 0., z], away).clamp(-1., 1.).acos().to_degrees()
}

/// The height it strafes somebody from, over their head.
fn above([x, y, z]: [f64; 3], from: [f64; 3]) -> [f64; 3] {
    let far = (x - from[0]).hypot(z - from[2]);
    [x, y + (0.4 + far / 80. - 1.).min(10.), z]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| a[i] * b[i]).sum()
}

fn unit(v: [f64; 3]) -> [f64; 3] {
    let length = dot(v, v).sqrt();
    if length < 1e-5 {
        [0.; 3]
    } else {
        v.map(|v| v / length)
    }
}

fn distance_squared(a: [f64; 3], b: [f64; 3]) -> f64 {
    let away = std::array::from_fn(|i| a[i] - b[i]);
    dot(away, away)
}

pub fn pose(mob: &Mob) -> Pose {
    Pose {
        pos: mob.pos,
        vel: mob.vel,
        yaw: mob.yaw,
        head_yaw: mob.head_yaw,
    }
}

fn mind(mob: &Mob) -> &Dragon {
    mob.data().unwrap()
}

pub(super) static DRAGON: MobType = MobType {
    attributes: &[(Attribute::CameraDistance, 16.)],
    riding: &Riding {
        height: |_| 3.,
        ..Riding::DEFAULT
    },
    translation: "entity.minecraft.ender_dragon",
    max_health: 200.,
    width: 16.,
    height: 8.,
    eye_height: 6.8_f32 as f64,
    speed: 0.7,
    navigation: &navigation::FARM_GROUND,
    follow_range: 16.,
    panic_speed: 0.,
    tempt_speed: 0.,
    breeding: None,
    hostile: Some(Hostile {
        targeting: PlayerTargeting {
            search_interval: 0,
            unseen_updates: 0,
            min_range: 0.,
        },
        despawn: Despawn {
            in_peaceful: false,
            near: f64::INFINITY,
            far: f64::INFINITY,
        },
        melee: None,
        ranged: None,
        burns_in_daylight: false,
        baby: None,
        armour: 0.,
        experience: 0,
    }),
    natural_spawn: None,
    food: None,
    tempt_item: None,
    tracking_range: 160.,
    descent_scale: None,
    appearance: None,
    voice: None,
    initial_state: [0; 5],
    sounds: &MobSounds {
        ambient: "minecraft:entity.ender_dragon.ambient",
        hurt: "minecraft:entity.ender_dragon.hurt",
        death: "minecraft:entity.generic.death",
        noises: |_| &Noises::NEUTRAL,
        ..MobSounds::BLOCK
    },
    hooks: MobHooks {
        monster_rules: MonsterRules::Exempt,
        turn: Some(crate::game::Game::dragon_turn),
        suffer: Some(crate::game::Game::hurt_dragon),
        parts: Some(&Parts {
            sizes: &SIZES,
            boxes: |mob| mind(mob).boxes(),
        }),
        shakes_off_effects: true,
        bottled_cloud: Some((
            "minecraft:dragon_breath",
            "minecraft:item.bottle.fill_dragonbreath",
        )),
        voice_volume: 5.,
        fire_immune: true,
        holds_breath: Some(|_| true),
        // Nothing pushes it off its perch.
        launch: Some(|game, slot, _| game.dragon(slot).phase.sitting()),
        data: Some(|| Box::<Dragon>::default()),
        metadata: Some(|mob, values| {
            let dragon = mind(mob);
            values.push((16, EntityData::VarInt(dragon.phase as i32)));
            if dragon.phase == Phase::Dying || mob.health <= 0. {
                values.push((play::ENTITY_POSE, EntityData::Pose(EntityPose::Dying)));
            }
        }),
        read_field: Some(|mob, key, value| {
            let Some(dragon) = mob.data_mut::<Dragon>() else {
                return false;
            };
            match key {
                "DragonPhase" => {
                    let phase = value.as_int().and_then(Phase::from_id);
                    dragon.phase = phase.unwrap_or(Phase::Circling);
                }
                "DragonDeathTime" => dragon.fading = value.as_int().unwrap_or_default(),
                "sitting_damage_received" => {
                    dragon.grievance = value.as_float().unwrap_or_default();
                }
                _ => return false,
            }
            true
        }),
        write_fields: Some(|mob, nbt| {
            let dragon = mind(mob);
            nbt.insert("DragonPhase", dragon.phase as i32);
            nbt.insert("DragonDeathTime", dragon.fading);
            nbt.insert("sitting_damage_received", dragon.grievance);
        }),
        ..MobHooks::DEFAULT
    },
};

#[cfg(test)]
mod tests;
