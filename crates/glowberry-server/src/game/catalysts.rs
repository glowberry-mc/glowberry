//! Deaths near a sculk catalyst feed it, and what it takes in spreads sculk.

use glowberry_data::{BlockState, SoundEventId, StaticRegistry};
use glowberry_features::sculk::{self, Ground};
use glowberry_protocol::{
    encode,
    packets::{block::BlockPos, play::LevelParticles},
};

use super::{Game, mobs::distance_squared};
use crate::{
    block::{BlockWorld, flags},
    entity::Slot,
    loot,
    world::{chunk::ChunkPos, vibrations::centre},
};

/// Clients draw charge from this, with nothing in it where the last went.
const CHARGE_EVENT: i32 = 3006;
/// How far from a charge its turn reads: room for growth is the widest look.
const LOOK: i32 = 4;

/// The world as sculk spreads over it.
struct Soil<'a, 'w>(&'a mut BlockWorld<'w>);

fn block(pos: [i32; 3]) -> BlockPos {
    BlockPos::new(pos[0], pos[1], pos[2])
}

impl Ground for Soil<'_, '_> {
    fn at(&self, pos: [i32; 3]) -> BlockState {
        self.0.block(block(pos))
    }

    fn put(&mut self, pos: [i32; 3], state: BlockState) {
        self.0.set_block(block(pos), state, flags::DEFAULT);
    }

    fn rustle(&mut self, pos: [i32; 3]) {
        self.0
            .play_sound(None, block(pos), "minecraft:block.sculk.spread", 1., 1.);
    }

    fn sprout(&mut self, pos: [i32; 3], state: BlockState) {
        if let Some(sound) = state.block().data().sound_group().place_sound {
            self.0.play_sound(None, block(pos), sound.name(), 1., 1.);
        }
    }

    fn fade(&mut self, pos: [i32; 3]) {
        self.0.level_event(None, CHARGE_EVENT, block(pos), 0);
    }

    fn reaches(&self, pos: [i32; 3]) -> bool {
        self.0.world().is_some_and(|world| in_reach(world, pos))
    }
}

/// Whether the chunks a charge could look at are loaded. Vanilla loads them.
fn in_reach(world: &crate::world::World, [x, _, z]: [i32; 3]) -> bool {
    let chunks = |v: i32| v.saturating_sub(LOOK) >> 4..=v.saturating_add(LOOK) >> 4;
    chunks(x).all(|x| chunks(z).all(|z| world.loaded(ChunkPos { x, z }).is_some()))
}

/// The data clients draw a charge from: how much there is, then the faces it
/// clings to.
fn drawn(amount: i32, faces: Option<u8>) -> i32 {
    let size = (f64::from(1 + amount).ln() / f64::from(2.3_f32)) as i32 + 1;
    size << 6 | i32::from(faces.unwrap_or_default())
}

impl Game {
    /// Has the nearest catalyst bloom for a death and take in its experience.
    /// Returns how much that was, or None with no catalyst in reach.
    pub(super) fn feed_catalyst(
        &mut self,
        death: [f64; 3],
        experience: impl FnOnce(&mut Self) -> i32,
    ) -> Option<i32> {
        let pos = self.world.nearest_catalyst(death)?;
        let points = experience(self);
        if points > 0 {
            self.world.charge_catalyst(pos, death, points);
        }
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        let state = level.block(pos);
        level.bloom(pos, state);
        let pitch = 0.6 + self.spawning.random.next_f32() * 0.4;
        let sound = SoundEventId::from_name("minecraft:block.sculk_catalyst.bloom").unwrap();
        level.play_sound(None, pos, sound.name(), 2., pitch);
        let effects = level.effects;
        self.apply_effects(effects);
        self.show_soul(pos);
        Some(points)
    }

    /// Feeds a dying mob to a catalyst. Whoever last hit it gets the credit.
    pub(super) fn feed_with_mob(&mut self, slot: Slot, death: [f64; 3]) -> bool {
        let Some(points) = self.feed_catalyst(death, |game| {
            loot::mob_experience(game.entities.mob(slot), &mut game.rng)
        }) else {
            return false;
        };
        let mob = self.entities.mob(slot);
        let credited = self
            .entities
            .attackers
            .get(&mob.id)
            .filter(|_| points > 0 && mob.player_damage_ticks > 0)
            .and_then(|&(id, _)| self.players.iter().position(|p| p.entity_id == id));
        if let Some(index) = credited {
            self.trigger(
                index,
                "minecraft:kill_mob_near_sculk_catalyst",
                Default::default(),
            );
        }
        true
    }

    fn show_soul(&self, pos: BlockPos) {
        let [x, y, z] = centre(pos);
        let position = [x, y + 0.65, z];
        let particle = StaticRegistry::get("minecraft:particle_type")
            .unwrap()
            .id_of("minecraft:sculk_soul")
            .unwrap();
        let body = encode(&LevelParticles {
            particle_id: particle as i32,
            override_limiter: false,
            always_show: false,
            uniform: false,
            position,
            delta: [0.2, 0., 0.2],
            speed: 0.,
            count: 2,
        });
        for player in &self.players {
            if distance_squared(player.position, position) < 1024. {
                player.send_bytes(body.clone());
            }
        }
    }

    /// Moves the charge a catalyst holds on by a tick.
    pub(super) fn spread_sculk(&mut self, index: usize, pos: BlockPos) {
        let charges = self.world.sculk_charges(pos);
        if charges.is_empty() {
            self.world.skip_inventory_ticker(index);
            return;
        }
        if !charges.iter().any(|c| in_reach(&self.world, c.pos)) {
            return;
        }
        let mut charges = self.world.take_charges(pos);
        let mut level = BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
        sculk::advance(
            &mut Soil(&mut level),
            &mut self.spawning.random,
            [pos.x, pos.y, pos.z],
            &mut charges,
            &sculk::LIVE,
            true,
        );
        for (turn, charge) in charges.iter().enumerate() {
            if charges[..turn].iter().all(|other| other.pos != charge.pos) {
                let data = drawn(charge.amount, charge.faces);
                level.level_event(None, CHARGE_EVENT, block(charge.pos), data);
            }
        }
        let effects = level.effects;
        if charges.is_empty() {
            self.world.skip_inventory_ticker(index);
        }
        self.world.keep_charges(pos, charges);
        self.apply_effects(effects);
    }
}

#[cfg(test)]
mod tests;
