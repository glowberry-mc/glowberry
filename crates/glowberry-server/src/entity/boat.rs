//! Boats and rafts differ in seat height and capacity. The item tag includes
//! both plain and chest variants, unlike the entity type tag.
use glowberry_data::{Aabb, EntityTypeId, ItemId, tags};
use glowberry_protocol::packets::block::{BlockPos, PlayerInput};

use super::{
    current::Immersion,
    physics::{self, BlockContact, Terrain},
    riding::{Cargo, MotionSync, Stride},
};
use crate::block_entity::StorageKind;

pub const WIDTH: f64 = 1.375;
pub const HEIGHT: f64 = 0.5625;
const GRAVITY: f64 = 0.04;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kind {
    item: ItemId,
}

impl Kind {
    pub fn names() -> impl Iterator<Item = &'static str> {
        tags::item::BOATS
            .ids()
            .iter()
            .map(|&id| ItemId(id).name())
            .filter(|name| EntityTypeId::from_name(name).is_some())
    }

    pub fn parse(name: &str) -> Option<Self> {
        let item = ItemId::from_name(name)?;
        (tags::item::BOATS.contains(item.0) && EntityTypeId::from_name(name).is_some())
            .then_some(Self { item })
    }

    pub fn name(self) -> &'static str {
        self.item.name()
    }

    pub fn chest(self) -> bool {
        tags::item::CHEST_BOATS.contains(self.item.0)
    }

    pub fn capacity(self) -> usize {
        if self.chest() { 1 } else { 2 }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WaterContact {
    Dry,
    Wet,
    /// Moved from dry land without carrying the driver's speed into the water.
    Teleported,
}

#[derive(Clone)]
pub struct Boat {
    pub id: i32,
    pub uuid: u128,
    pub kind: Kind,
    pub pos: [f64; 3],
    pub velocity: [f64; 3],
    pub rotation: [f32; 2],
    pub snare: super::physics::Snare,
    pub fall: f64,
    pub on_ground: bool,
    pub removed: bool,
    pub vehicle: i32,
    pub cargo: Cargo,
    pub age: u32,
    pub sync: MotionSync,
    pub hurt: f32,
    pub hurt_ticks: u8,
    pub hurt_reversed: bool,
    pub paddles: [bool; 2],
    pub bubbles: u8,
    pub submerged: u8,
    pub water: WaterContact,
    stride: Stride,
    airborne: bool,
    turn: f32,
}

#[derive(Clone, Copy)]
pub enum Pilot {
    Free,
    Reported,
    Keys(PlayerInput),
}

/// What a boat went through in one tick.
pub struct Passage {
    /// Whoever is aboard has to leave.
    pub eject: bool,
    /// It was in water as its turn began.
    pub wet: bool,
    /// Cells of bubbles breaking against the hull.
    pub bubbling: u8,
    /// The game event of the stride it ended.
    pub stride: Option<u16>,
}

impl Boat {
    pub fn new(kind: Kind, uuid: u128, pos: [f64; 3], rotation: [f32; 2]) -> Self {
        Self {
            id: 0,
            uuid,
            kind,
            pos,
            rotation,
            velocity: [0.; 3],
            snare: Default::default(),
            fall: 0.,
            on_ground: false,
            removed: false,
            vehicle: 0,
            cargo: Cargo::new(kind.chest().then_some(StorageKind::Chest)),
            age: 0,
            sync: MotionSync {
                base: pos,
                rotation,
                ..Default::default()
            },
            hurt: 0.,
            hurt_ticks: 0,
            hurt_reversed: false,
            paddles: [false; 2],
            bubbles: 0,
            submerged: 0,
            water: WaterContact::Dry,
            stride: Stride::default(),
            airborne: false,
            turn: 0.,
        }
    }

    pub fn bounds(&self) -> Aabb {
        let [x, y, z] = self.pos;
        Aabb {
            min: [x - WIDTH / 2., y, z - WIDTH / 2.],
            max: [x + WIDTH / 2., y + HEIGHT, z + WIDTH / 2.],
        }
    }

    pub fn seat(&self, offset: f64, first: bool, double: bool, forward: f64) -> [f64; 3] {
        let [x, y, z] = self.pos;
        let height = if self.kind.name().ends_with("_raft") {
            0.5
        } else {
            0.1875
        };
        let along = if double {
            (if first { 0.2 } else { -0.6 }) + forward
        } else if self.kind.chest() {
            0.15
        } else {
            0.
        };
        let (sin, cos) = f64::from(self.rotation[0]).to_radians().sin_cos();
        [x - along * sin, y + height - offset, z + along * cos]
    }

    pub fn set_paddles(&mut self, paddles: [bool; 2]) {
        self.sync.dirty |= self.paddles != paddles;
        self.paddles = paddles;
    }

    fn steer(&mut self, input: PlayerInput) {
        // The input trace separates the yaw increment from thrust. Opposite
        // turns cancel, but forward and reverse together still propel the boat.
        let turn = match input.0 & 12 {
            4 => -1.,
            8 => 1.,
            _ => 0.,
        };
        let thrust = match input.0 & 3 {
            1 => 0.04,
            2 => -0.005,
            3 => 0.035,
            _ if turn != 0. => 0.005,
            _ => 0.,
        };
        self.set_paddles(if input.0 & 1 != 0 {
            [true; 2]
        } else {
            [turn > 0., turn < 0.]
        });
        self.turn += turn;
        self.rotation[0] += self.turn;
        let [dx, dz] = physics::heading(self.rotation[0]).map(|d| f64::from(d * thrust));
        self.velocity[0] += dx;
        self.velocity[2] += dz;
    }
}

/// The keel and the rim can be in different cells. A sloping stream
/// supports the hull at the highest surface under it.
#[derive(Default)]
struct Water {
    surface: Option<f64>,
    under: bool,
    flowing: bool,
    column: Option<bool>,
    /// How many cells of the surface it is over have bubbles breaking.
    bubbling: u8,
}

impl Water {
    fn sample(world: &dyn Terrain, bounds: Aabb, mut after_move: Option<&mut f64>) -> Self {
        let mut water = Self::default();
        let [x0, y0, z0] = bounds.min.map(|n| n.floor() as i32);
        let [x1, _, z1] = bounds.max.map(|n| n.ceil() as i32);
        let rim = bounds.max[1] + 0.001;
        let keel = (bounds.min[1] + 0.001).floor() as i32;
        for x in x0..x1 {
            for z in z0..z1 {
                for y in y0..=rim.floor() as i32 {
                    let pos = BlockPos::new(x, y, z);
                    let state = world.block(pos);
                    let fluid = state.data().fluid;
                    if !fluid.is_water() {
                        continue;
                    }
                    let above = world.block(BlockPos::new(x, y + 1, z)).data();
                    let top = f64::from(y as f32 + physics::fluid_level(fluid, above.fluid));
                    if top > rim {
                        water.under = true;
                        water.flowing |= !fluid.is_source();
                    }
                    if let Some(down) = crate::block::bubble::drag(state)
                        && f64::from(y) < bounds.max[1] - 1e-5
                    {
                        if above.fluid.is_empty() && above.collision.boxes().is_empty() {
                            water.column = Some(down);
                            water.bubbling += 1;
                        } else if let Some(v) = after_move.as_deref_mut() {
                            // A covered cell gives an immediate push instead of
                            // starting the surface countdown.
                            *v = if down {
                                (*v - 0.06).max(-0.3)
                            } else {
                                (*v + 0.12).min(0.7)
                            };
                        }
                    }
                    // Water beside the hull bears it only from the keel's own
                    // cell, or by swamping it.
                    if top <= bounds.min[1] || y > keel && top <= rim {
                        continue;
                    }
                    water.surface = Some(top.max(water.surface.unwrap_or(top)));
                }
            }
        }
        water
    }
}

fn grip(world: &dyn Terrain, hull: Aabb) -> Option<f32> {
    let mut sum = 0_f32;
    let mut count = 0;
    let y = (hull.min[1] - 0.001).floor() as i32;
    for x in hull.min[0].floor() as i32..hull.max[0].ceil() as i32 {
        for z in hull.min[2].floor() as i32..hull.max[2].ceil() as i32 {
            let state = world.block(BlockPos::new(x, y, z));
            let origin = state.data().shape_origin([x, y, z]);
            if state.data().collision.boxes().iter().any(|b| {
                b.max[1] + origin[1] > hull.min[1] - 0.001
                    && b.min[1] + origin[1] < hull.min[1]
                    && [0, 2].iter().all(|&i| {
                        b.max[i] + origin[i] > hull.min[i] && b.min[i] + origin[i] < hull.max[i]
                    })
            }) {
                sum += state.block().data().friction;
                count += 1;
            }
        }
    }
    (count > 0).then_some(sum / count as f32)
}

impl Boat {
    /// One tick of movement.
    pub fn advance(&mut self, world: &dyn Terrain, pilot: Pilot, obstacles: &[Aabb]) -> Passage {
        let water = Water::sample(world, self.bounds(), None);
        self.submerged = if water.under {
            self.submerged.saturating_add(1)
        } else {
            0
        };
        let eject = self.submerged >= 60;
        let pilot = if eject { Pilot::Free } else { pilot };
        if matches!(pilot, Pilot::Free) {
            self.set_paddles([false; 2]);
        }
        if matches!(pilot, Pilot::Reported) {
            // A controlling client already moved the hull. Carry out the
            // server's immersion checks without integrating its motion again.
            self.velocity = [0.; 3];
        } else {
            let around = self.drift(world, &water);
            if let Pilot::Keys(keys) = pilot {
                self.steer(keys);
            }
            let hull = self.bounds();
            let wanted = self.snare.take_move(&mut self.velocity);
            let moved = physics::collide_body(world, &hull, wanted, self.fall, false);
            let moved = physics::clip_move(obstacles, &hull, moved.delta);
            self.on_ground = wanted[1] < 0. && moved.delta[1] != wanted[1];
            moved.apply_to(&mut self.pos, wanted);
            for (axis, d) in moved.delta.into_iter().enumerate() {
                if d != self.velocity[axis] {
                    self.velocity[axis] = 0.;
                }
            }
            let hull = self.bounds();
            if self.on_ground {
                let falls = [GRAVITY, 1.];
                physics::touch_down(
                    world,
                    &hull,
                    moved.delta,
                    wanted[1],
                    falls,
                    &mut self.velocity,
                );
            }
            if self.on_ground && (self.velocity[0] != 0. || self.velocity[2] != 0.) {
                let factor = f64::from(physics::grip(world, self.pos, || {
                    physics::footing(world, &hull, Some(moved.delta), physics::REACH)
                }));
                self.velocity[0] *= factor;
                self.velocity[2] *= factor;
            }
            let contact = Water::sample(world, hull, Some(&mut self.velocity[1]));
            self.record_fall(
                moved.delta[1],
                around.water().is_some() || contact.surface.is_some(),
            );
            // Blocks act on a hull once for the way it came and once more where
            // it stops, as they do on a cart.
            let mut slides =
                |path| BlockContact::slides(world, hull, path, self.on_ground, &mut self.velocity);
            let path = slides([moved.delta, wanted]);
            let end = slides([[0.; 3]; 2]);
            self.snare = path.snare;
            if end.snare != physics::Snare::Free {
                self.snare = end.snare;
            }
            if path.bush || self.snare != physics::Snare::Free {
                self.fall = 0.;
            } else if path.slid || end.slid {
                self.fall = -moved.delta[1];
            }
            if around.lava().is_some() {
                self.fall *= 0.5;
            }
            let eject = self.bubble(contact.column, pilot) || eject;
            return Passage {
                eject,
                wet: around.water().is_some(),
                bubbling: contact.bubbling,
                stride: self
                    .stride
                    .travel(moved.delta, self.on_ground, around.water().is_some()),
            };
        }
        let wet = Immersion::touches_water(world, self.bounds());
        Passage {
            eject: self.bubble(water.column, pilot) || eject,
            wet,
            bubbling: water.bubbling,
            stride: None,
        }
    }

    /// Its driver moved it by `delta`. Returns the game event of the stride
    /// that ended, if one did.
    pub fn report(&mut self, world: &dyn Terrain, delta: [f64; 3]) -> Option<u16> {
        let wet = Water::sample(world, self.bounds(), None).surface.is_some();
        self.record_fall(delta[1], wet);
        self.stride.travel(delta, self.on_ground, wet)
    }

    fn record_fall(&mut self, dy: f64, wet: bool) {
        if self.on_ground || wet {
            self.fall = 0.;
        } else if dy < 0. {
            self.fall -= dy;
        }
    }

    /// Returns the fluids the hull was in.
    fn drift(&mut self, world: &dyn Terrain, water: &Water) -> Immersion {
        let gravity = if self.cargo.saved.no_gravity {
            0.
        } else {
            GRAVITY
        };
        let around = Immersion::of(world, self.bounds());
        around.carry(&mut self.velocity);
        let drag = if let Some(surface) = water.surface {
            if self.airborne {
                // First contact in the splash trace leaves the keel 0.4615
                // blocks below the upper face of the water cell.
                // If the hull would overlap a low ceiling, keep falling instead.
                let y = surface.ceil() - 0.4615;
                let hull = physics::shifted(&self.bounds(), 1, y - self.pos[1]);
                if !physics::is_stuck(world, &hull) {
                    self.pos[1] = y;
                    self.velocity[1] = 0.;
                }
                self.airborne = false;
                return around;
            }
            if water.flowing {
                self.velocity[1] -= 0.0007;
                0.9
            } else {
                // The NoGravity runs isolate the lift that balances a boat at
                // 65% immersion. A swamped hull gets only the lift for 1%.
                const LIFT: f64 = 0.75 * GRAVITY / (HEIGHT * 0.65);
                let depth = if water.under {
                    HEIGHT * 0.01
                } else {
                    surface - self.pos[1]
                };
                self.velocity[1] = 0.75 * (self.velocity[1] - gravity) + LIFT * depth;
                if water.under { 0.45 } else { 0.9 }
            }
        } else {
            self.velocity[1] -= gravity;
            let ground = grip(world, self.bounds());
            self.airborne = ground.is_none();
            ground.unwrap_or(0.9)
        };
        self.turn *= drag;
        self.velocity[0] *= f64::from(drag);
        self.velocity[2] *= f64::from(drag);
        around
    }

    fn bubble(&mut self, column: Option<bool>, pilot: Pilot) -> bool {
        let Some(down) = column else {
            self.sync.dirty |= self.bubbles != 0;
            self.bubbles = 0;
            return false;
        };
        self.sync.dirty = true;
        if self.bubbles == 0 {
            self.bubbles = 60;
        }
        self.bubbles -= 1;
        if self.bubbles != 0 {
            return false;
        }
        self.velocity[1] = if down {
            self.velocity[1] - 0.7
        } else {
            match pilot {
                Pilot::Free => 0.6,
                Pilot::Keys(_) => 2.7,
                Pilot::Reported => 0.,
            }
        };
        self.sync.impulse = true;
        down
    }
}
