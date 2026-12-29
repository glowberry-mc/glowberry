//! The state carried by a falling block and the movement common to all of them.

pub const UPDATE_INTERVAL: u8 = 20;

use std::sync::Arc;

use glowberry_data::{Aabb, BlockState, block};
use glowberry_nbt::Compound;
use glowberry_protocol::packets::block::BlockPos;

use super::{
    mob::block_at,
    physics::{self, Terrain},
};

pub const NAME: &str = "minecraft:falling_block";

#[derive(Clone)]
pub struct FallingBlock {
    pub portal_cooldown: u16,
    pub fire: i16,
    pub uuid: u128,
    pub pos: [f64; 3],
    pub velocity: [f64; 3],
    pub rotation: [f32; 2],
    pub origin: BlockPos,
    pub id: i32,
    pub state: BlockState,
    pub age: i32,
    pub snare: super::physics::Snare,
    pub fall_distance: f64,
    /// Even after a column launches it clear of the water, a falling
    /// block never starts accumulating fall distance again.
    pub soaked: bool,
    pub damage_per_block: f32,
    pub max_damage: i32,
    pub hurt_entities: bool,
    pub drop_item: bool,
    pub cancel_drop: bool,
    pub no_gravity: bool,
    pub on_ground: bool,
    pub removed: bool,
    pub block_entity: Option<Arc<Compound>>,
    pub extra: Option<Arc<Compound>>,
}

impl FallingBlock {
    pub fn new(uuid: u128, pos: [f64; 3], state: BlockState) -> Self {
        Self {
            uuid,
            pos,
            velocity: [0.0; 3],
            rotation: [0.0; 2],
            origin: block_at(pos),
            portal_cooldown: 0,
            fire: 0,
            id: 0,
            state,
            age: 0,
            snare: Default::default(),
            fall_distance: 0.0,
            soaked: false,
            damage_per_block: 0.0,
            max_damage: 40,
            hurt_entities: false,
            drop_item: true,
            cancel_drop: false,
            no_gravity: false,
            on_ground: false,
            removed: false,
            block_entity: None,
            extra: None,
        }
    }

    pub fn bounds(&self) -> Aabb {
        let [x, y, z] = self.pos;
        let width = f64::from(0.98_f32);
        let half = width / 2.0;
        Aabb {
            min: [x - half, y, z - half],
            max: [x + half, y + width, z + half],
        }
    }

    pub fn apply_drag(&mut self) {
        self.velocity = self.velocity.map(|speed| speed * f64::from(0.98_f32));
    }

    pub fn advance(&mut self, terrain: &dyn Terrain) -> bool {
        self.age = self.age.saturating_add(1);
        if !self.no_gravity {
            self.velocity[1] -= 0.04;
        }
        let wanted = self.snare.take_move(&mut self.velocity);
        let moved =
            physics::collide_body(terrain, &self.bounds(), wanted, self.fall_distance, true);
        for (axis, delta) in moved.delta.into_iter().enumerate() {
            self.pos[axis] += delta;
        }
        self.on_ground = moved.landed(wanted[1]);
        if !self.on_ground && moved.delta[1] < 0.0 {
            self.fall_distance -= moved.delta[1];
        }
        for axis in [0, 2] {
            if moved.collided[axis] {
                self.velocity[axis] = 0.0;
            }
        }
        let bounds = self.bounds();
        if self.on_ground {
            let falls = [0.04, f64::from(0.98_f32)];
            physics::touch_down(
                terrain,
                &bounds,
                moved.delta,
                wanted[1],
                falls,
                &mut self.velocity,
            );
        }
        let contact = physics::BlockContact::apply(
            terrain,
            bounds,
            [moved.delta, wanted],
            self.on_ground,
            &mut self.velocity,
        );
        self.snare = contact.snare;
        if !self.soaked {
            self.soaked = super::current::Immersion::still(terrain, bounds)
                .water()
                .is_some();
        }
        if self.soaked {
            self.fall_distance = 0.;
        } else if contact.breaks_fall() {
            self.fall_distance = (-moved.delta[1]).max(0.);
        }
        moved.collided.contains(&true)
    }

    pub fn anvil(&self) -> bool {
        let id = self.state.block();
        id == block::ANVIL.block()
            || id == block::CHIPPED_ANVIL.block()
            || id == block::DAMAGED_ANVIL.block()
    }

    pub fn chip_anvil(&mut self) {
        let next = match self.state.block() {
            id if id == block::ANVIL.block() => block::CHIPPED_ANVIL,
            id if id == block::CHIPPED_ANVIL.block() => block::DAMAGED_ANVIL,
            _ => {
                self.cancel_drop = true;
                return;
            }
        };
        self.state = next
            .with(
                glowberry_data::property::FACING,
                self.state.get(glowberry_data::property::FACING).unwrap(),
            )
            .unwrap_or(next);
    }
}
