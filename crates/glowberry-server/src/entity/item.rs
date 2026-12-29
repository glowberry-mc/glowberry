//! Dropped items: vanilla's `minecraft:item` entity.

use glowberry_data::Aabb;
use glowberry_protocol::{item::ItemStack, packets::block::BlockPos};

use super::{
    current::{Immersion, Soaked},
    physics::{self, BubbleSurfaces, Floor, Terrain},
    saved::SavedFields,
};
use crate::{rng::Rng, world::chunk::MIN_Y};

/// Half the width of an item's box; it is 0.25 wide and 0.25 tall.
pub const HALF_WIDTH: f64 = 0.125;
pub const HEIGHT: f64 = 0.25;
/// An item floats once its base is this far under a fluid's surface.
const FLOAT_DEPTH: f64 = 0.1;
/// Five minutes, after which an item despawns.
pub const LIFETIME: i16 = 6000;
/// A pickup delay that never runs out.
pub const NEVER_PICK_UP: i16 = 32767;
/// An age that never advances.
pub const NEVER_DESPAWN: i16 = -32768;
/// The delay on items blocks drop.
pub const BLOCK_DROP_DELAY: i16 = 10;
/// The delay on items players throw or drop on death.
pub const THROWN_DELAY: i16 = 40;

#[derive(Clone)]
pub struct DroppedItem {
    /// Network id, never reused.
    pub id: i32,
    pub uuid: u128,
    pub pos: [f64; 3],
    /// Blocks per tick.
    pub vel: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub stack: ItemStack,
    pub age: i16,
    pub pickup_delay: i16,
    pub on_ground: bool,
    pub snare: super::physics::Snare,
    pub fall: f64,
    /// It came down on its last move. It stays so while it lies too still to
    /// move, and vanilla sends its landing again on each of those ticks.
    pub settling: bool,
    pub soaked: Soaked,
    /// Ticks since it was added to the world, as vanilla counts them.
    pub ticks: u32,
    pub thrower: Option<u128>,
    /// Only this player may pick it up.
    pub owner: Option<u128>,
    /// Gone, to be removed from the world at the end of the tick.
    pub removed: bool,
    pub sync: SyncState,
    pub saved: SavedFields,
}

/// What viewers were last told about an entity.
#[derive(Clone, Copy, Debug, Default)]
pub struct SyncState {
    /// Position the next relative move is measured from.
    pub base: [f64; 3],
    pub velocity: [f64; 3],
    pub on_ground: bool,
    /// Ticks since tracking began, for vanilla's update interval. The first
    /// has gone by before an entity moves.
    pub ticks: u32,
    /// Moves sent since the last absolute position.
    pub since_teleport: u32,
    /// Something changed sharply (a bounce or a landing) and viewers should
    /// hear now rather than at the next interval.
    pub urgent: bool,
    /// The stack changed, so viewers need its entity data.
    pub stack_changed: bool,
}

/// What a tick of movement did to an item.
#[derive(Default)]
pub struct Drift {
    /// It is over another block.
    pub moved: bool,
    pub bubbles: BubbleSurfaces,
    pub splashed: bool,
    pub landed: bool,
}

impl DroppedItem {
    pub fn new(
        id: i32,
        uuid: u128,
        pos: [f64; 3],
        vel: [f64; 3],
        stack: ItemStack,
        rng: &mut Rng,
    ) -> Self {
        Self {
            id,
            uuid,
            pos,
            vel,
            yaw: rng.next_f32() * 360.0,
            pitch: 0.0,
            stack,
            age: 0,
            pickup_delay: 0,
            on_ground: false,
            snare: Default::default(),
            fall: 0.,
            settling: false,
            soaked: Soaked::default(),
            ticks: 0,
            thrower: None,
            owner: None,
            removed: false,
            sync: SyncState {
                base: pos,
                velocity: vel,
                ticks: 1,
                ..SyncState::default()
            },
            saved: SavedFields::default(),
        }
    }

    pub fn bbox(&self) -> Aabb {
        let [x, y, z] = self.pos;
        Aabb {
            min: [x - HALF_WIDTH, y, z - HALF_WIDTH],
            max: [x + HALF_WIDTH, y + HEIGHT, z + HALF_WIDTH],
        }
    }

    /// Whether it may merge with another item: alive, not fake, not about to
    /// despawn and not already a full stack.
    pub fn mergeable(&self) -> bool {
        !self.removed
            && self.pickup_delay != NEVER_PICK_UP
            && self.age != NEVER_DESPAWN
            && self.age < LIFETIME
            && self.stack.count() < i32::from(self.stack.max_stack_size())
    }

    /// Moves the item before block contacts, merging and ageing.
    /// Changing block positions makes the item look for stacks to merge with sooner.
    pub(super) fn move_for_tick(&mut self, terrain: &dyn Terrain, rng: &mut Rng) -> Drift {
        self.ticks += 1;
        if self.stack.is_empty() || self.pos[1] < f64::from(MIN_Y - 64) {
            self.removed = true;
            return Drift::default();
        }
        if self.pickup_delay > 0 && self.pickup_delay != NEVER_PICK_UP {
            self.pickup_delay -= 1;
        }
        let old_pos = self.pos;
        let old_bbox = self.bbox();
        let old_vel = self.vel;

        let afloat = Immersion::of(terrain, old_bbox);
        if self.ticks == 1 {
            // One that starts in water makes no splash.
            self.soaked.enters(afloat.water().is_some());
        }
        afloat.carry(&mut self.vel);
        let drag = match (afloat.water(), afloat.lava()) {
            (Some(depth), _) if depth > FLOAT_DEPTH => Some(f64::from(0.99f32)),
            (_, Some(depth)) if depth > FLOAT_DEPTH => Some(f64::from(0.95f32)),
            _ => None,
        };
        match drag {
            Some(drag) => {
                self.vel[0] *= drag;
                self.vel[2] *= drag;
                if self.vel[1] < f64::from(0.06f32) {
                    self.vel[1] += f64::from(5.0e-4f32);
                }
            }
            None if !self.saved.no_gravity => self.vel[1] -= 0.04,
            None => {}
        }

        let bounds = terrain.border_bounds();
        let bbox = self.bbox();
        // The border acts like a solid block only within one block of its edge.
        let near_edge = [0, 2]
            .into_iter()
            .zip(bounds)
            .all(|(axis, [lo, hi])| self.pos[axis] > lo - 1. && self.pos[axis] < hi + 1.);
        let can_rest = self.on_ground && (self.ticks as i64 + i64::from(self.id)) % 4 != 0;
        let mut floor = Floor::new(terrain, &bbox, [0.; 3], true);
        let stuck = if can_rest && Floor::sliding(self.vel) {
            floor.item_stuck()
        } else {
            physics::is_stuck(terrain, &bbox)
        };
        // A push from the border still lets the item land on the floor.
        if stuck || (near_edge && !physics::inside_border(bounds, &bbox, 1e-7)) {
            self.push_out(terrain, rng);
        }

        let resting = can_rest
            && self.vel[0] * self.vel[0] + self.vel[2] * self.vel[2] <= f64::from(1.0e-5f32);
        let bubbles = if resting && !stuck {
            {
                let contact = floor.contact::<true>([0.; 3], &mut self.vel);
                self.snare = contact.snare;
                contact.surfaces
            }
        } else if !resting {
            self.step(terrain, stuck)
        } else {
            BubbleSurfaces::new()
        };

        // The current takes hold again wherever the item ends up.
        let afloat = if self.pos == old_pos {
            afloat
        } else {
            afloat.after(terrain, self.bbox())
        };
        afloat.carry(&mut self.vel);
        self.fall = physics::fall_after(
            self.fall,
            self.pos[1] - old_pos[1],
            self.on_ground || afloat.water().is_some(),
        );
        // Viewers hear of every bob, but nothing once it lies still.
        self.sync.urgent |= afloat.water().is_some() || afloat.lava().is_some();

        let change: f64 = (0..3).map(|i| (self.vel[i] - old_vel[i]).powi(2)).sum();
        if change > 0.01 {
            self.sync.urgent = true;
        }
        Drift {
            moved: old_pos.map(physics::cell) != self.pos.map(physics::cell),
            bubbles,
            splashed: self.soaked.enters(afloat.water().is_some()),
            landed: self.settling && afloat.water().is_none(),
        }
    }

    pub(super) fn age_after_tick(&mut self) {
        if !self.removed && self.age != NEVER_DESPAWN {
            self.age = self.age.saturating_add(1);
            self.removed = self.age >= LIFETIME;
        }
    }

    #[cfg(test)]
    fn tick(&mut self, terrain: &dyn Terrain, rng: &mut Rng) {
        self.move_for_tick(terrain, rng);
        self.age_after_tick();
    }

    /// Moves by the velocity, then applies friction and bounces.
    fn step(&mut self, terrain: &dyn Terrain, through_blocks: bool) -> BubbleSurfaces {
        let wanted = self.snare.take_move(&mut self.vel);
        let moved = if through_blocks {
            physics::Moved {
                delta: wanted,
                collided: [false; 3],
            }
        } else {
            physics::collide_body(terrain, &self.bbox(), wanted, self.fall, false)
        };
        moved.apply_to(&mut self.pos, wanted);
        self.on_ground = moved.landed(wanted[1]);
        self.settling = self.on_ground && moved.delta[1] < 0.;
        if moved.collided[0] {
            self.vel[0] = 0.0;
        }
        if moved.collided[2] {
            self.vel[2] = 0.0;
        }
        let bounds = self.bbox();
        let mut floor = Floor::new(terrain, &bounds, moved.delta, self.on_ground);
        if self.on_ground {
            floor.touch_down(wanted[1], [0.04, f64::from(0.98_f32)], &mut self.vel);
        } else if moved.collided[1] {
            self.vel[1] = 0.0;
        }

        let bubbles = if through_blocks {
            BubbleSurfaces::new()
        } else {
            let contact = floor.contact::<true>(wanted, &mut self.vel);
            self.snare = contact.snare;
            if self.snare != physics::Snare::Free {
                self.fall = 0.;
            }
            contact.surfaces
        };
        let air = f64::from(0.98f32);
        self.vel[1] *= air;
        // What is underneath only matters to an item sliding over it.
        if self.vel[0] != 0.0 || self.vel[2] != 0.0 {
            let friction = if self.on_ground {
                floor.at(physics::LONG_REACH).block().data().friction
            } else {
                1.
            };
            let ground = f64::from(0.98f32 * friction);
            let grip = f64::from(physics::grip(terrain, self.pos, || {
                floor.at(physics::LONG_REACH)
            }));
            for axis in [0, 2] {
                self.vel[axis] = self.vel[axis] * ground * grip;
            }
        }
        if self.on_ground && self.vel[1] < 0.0 {
            self.vel[1] *= -0.5;
        }
        bubbles
    }

    /// Vanilla's way out of a block: a push along the nearest open side, or up.
    fn push_out(&mut self, terrain: &dyn Terrain, rng: &mut Rng) {
        let bbox = self.bbox();
        let centre = [self.pos[0], (bbox.min[1] + bbox.max[1]) / 2.0, self.pos[2]];
        let block = centre.map(|v| v.floor() as i32);
        let within = std::array::from_fn::<f64, 3, _>(|i| centre[i] - f64::from(block[i]));
        // North, south, west, east, up: (axis, positive).
        let sides = [(2, false), (2, true), (0, false), (0, true), (1, true)];
        let mut best = (1, true);
        let mut closest = f64::MAX;
        for (axis, positive) in sides {
            let mut neighbour = block;
            neighbour[axis] += if positive { 1 } else { -1 };
            let state = terrain.block(BlockPos::new(neighbour[0], neighbour[1], neighbour[2]));
            if physics::is_full_block(state) {
                continue;
            }
            let distance = if positive {
                1.0 - within[axis]
            } else {
                within[axis]
            };
            if distance < closest {
                closest = distance;
                best = (axis, positive);
            }
        }
        let speed = f64::from(rng.next_f32() * 0.2 + 0.1);
        let (axis, positive) = best;
        for v in &mut self.vel {
            *v *= 0.75;
        }
        self.vel[axis] = if positive { speed } else { -speed };
    }
}

#[cfg(test)]
mod tests {
    use glowberry_data::{ItemId, block};

    use super::*;
    use crate::entity::physics::tests::Grid;

    fn item(grid_y: f64, vel: [f64; 3]) -> DroppedItem {
        let stack = ItemStack::new(ItemId::from_name("minecraft:stone").unwrap(), 1, None);
        let mut rng = Rng::seeded(1);
        DroppedItem::new(1, 1, [0.5, grid_y, 0.5], vel, stack, &mut rng)
    }

    #[test]
    fn submerged_upward_column_moves_items_at_vanilla_speeds() {
        let mut grid = Grid::default();
        grid.0
            .insert((0, 100, 0), crate::block::bubble::column(false));
        grid.0.insert((0, 101, 0), block::WATER);
        let mut entity = item(100.2, [0.0; 3]);
        let mut rng = Rng::seeded(1);
        for (height, speed) in [
            (100.200500000, 0.059290001),
            (100.260290001, 0.117394203),
            (100.377684205, 0.173846323),
        ] {
            entity.tick(&grid, &mut rng);
            assert!((entity.pos[1] - height).abs() < 1.0e-9);
            assert!((entity.vel[1] - speed).abs() < 1.0e-9);
        }
    }

    #[test]
    fn falls_with_vanilla_gravity_and_drag() {
        // In the air, each tick adds -0.04 then keeps 98% of the speed.
        let grid = Grid::default();
        let mut entity = item(100.0, [0.0, 0.2, 0.0]);
        let mut rng = Rng::seeded(1);
        let mut expected_y = 100.0;
        let mut expected_vy = 0.2;
        for _ in 0..10 {
            entity.tick(&grid, &mut rng);
            expected_vy -= 0.04;
            expected_y += expected_vy;
            expected_vy *= f64::from(0.98f32);
            assert!((entity.pos[1] - expected_y).abs() < 1e-12);
            assert!((entity.vel[1] - expected_vy).abs() < 1e-12);
        }
    }

    #[test]
    fn slides_to_a_stop_with_block_friction() {
        // On stone (friction 0.6) horizontal speed falls by 0.6 * 0.98 a tick.
        let grid = Grid::floor(block::STONE, 63);
        let mut entity = item(64.0, [0.1, 0.0, 0.0]);
        entity.on_ground = true;
        let mut rng = Rng::seeded(1);
        entity.tick(&grid, &mut rng);
        assert!(entity.on_ground);
        assert_eq!(entity.pos[1], 64.0);
        assert!((entity.vel[0] - 0.1 * f64::from(0.98f32 * 0.6)).abs() < 1e-9);
        // Ice keeps far more of it.
        let ice = Grid::floor(block::ICE, 63);
        let mut entity = item(64.0, [0.1, 0.0, 0.0]);
        entity.on_ground = true;
        entity.tick(&ice, &mut rng);
        assert!((entity.vel[0] - 0.1 * f64::from(0.98f32 * 0.98)).abs() < 1e-9);
    }

    #[test]
    fn tiny_sideways_speed_still_feels_slime_between_moves() {
        crate::world::tests::scratch_world("tiny-slide", |world| {
            let pos = BlockPos::new(0, 63, 0);
            world.set_block(pos, block::SLIME_BLOCK);
            let mut entity = item(64., [1e-20, 0., 0.]);
            entity.id = 4;
            let mut rng = Rng::seeded(1);
            // Vanilla keeps slowing the item even when its position cannot change.
            for speed in [3.1360001564025874e-21, 1.2794880638122557e-21] {
                entity.tick(world, &mut rng);
                assert_eq!(entity.vel[0], speed);
            }
            world.set_block(pos, block::STONE);
            let speed = entity.vel[0];
            entity.tick(world, &mut rng);
            assert_eq!(entity.vel[0], speed);
        });
    }

    #[test]
    fn despawns_after_five_minutes() {
        let grid = Grid::floor(block::STONE, 63);
        let mut entity = item(64.0, [0.0; 3]);
        let mut rng = Rng::seeded(1);
        for _ in 0..5999 {
            entity.tick(&grid, &mut rng);
        }
        assert!(!entity.removed);
        entity.tick(&grid, &mut rng);
        assert!(entity.removed);
    }
}
