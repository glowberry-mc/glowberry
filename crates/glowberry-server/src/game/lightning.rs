//! Storms choose an exposed column, then a rod or a living target.
//! A summoned bolt instead lands at the coordinates the command supplied.

use glowberry_anvil::Difficulty;
use glowberry_data::{Aabb, property::Direction, tags};
use glowberry_protocol::packets::{block::BlockPos, play::GameMode};
use glowberry_terrain::random::{Legacy, Rng};
use smallvec::SmallVec;

use super::{Game, fixtures::Force};
use crate::{
    block::{Precipitation, burning_at, flags, relative, strike_rod},
    entity::{
        ARROWS, BOATS, CARTS, CRYSTALS, FALLING_BLOCKS, ITEMS, ORBS, Slot, TNT, intersects,
        mob::{
            block_at, nether,
            vanilla::{copper, creeper, storm},
        },
        prop::{Kind, Prop},
    },
    vitals::DamageKind,
    world::chunk::ChunkPos,
};

mod criteria;
#[cfg(test)]
mod tests;
mod traps;
pub(super) use traps::enchant_gear;

pub(super) const NAME: &str = "minecraft:lightning_bolt";

pub(super) struct Bolt {
    pub(super) id: i32,
    pub(super) position: [f64; 3],
    flashes: i32,
    wait: i32,
    visual: bool,
    cause: Option<i32>,
    fires: u8,
    hit: SmallVec<[i32; 4]>,
    pub(super) random: Legacy,
}

fn foot(pos: BlockPos) -> [f64; 3] {
    [
        f64::from(pos.x) + 0.5,
        f64::from(pos.y),
        f64::from(pos.z) + 0.5,
    ]
}

impl Game {
    pub(super) fn tick_storm(&mut self, chunk: ChunkPos) {
        if self.rng.below(100_000) != 0 {
            return;
        }
        let offset = self.rng.below(256) as usize;
        let (x, z) = (offset & 15, offset >> 4);
        let height = self.world.loaded(chunk).unwrap().height(2, x, z);
        let column = BlockPos::new(chunk.x * 16 + x as i32, height, chunk.z * 16 + z as i32);
        let target = self.lightning_target(column);
        if !self.world.rains_at(target)
            || self.world.precipitation_at(target) != Some(Precipitation::Rain)
        {
            return;
        }
        let below = self.world.block(relative(target, Direction::Down));
        let trap = !tags::block::LIGHTNING_RODS.contains(below.block().0)
            && self
                .world
                .game_rules()
                .get_bool("minecraft:spawn_mobs", true)
            && self.rng.next_f32()
                < self.world.regional_difficulty(ChunkPos::of_block(target)) * 0.01;
        let pos = foot(target);
        if trap {
            self.spawn_trap(pos);
        }
        self.strike(pos, trap, None);
    }

    fn lightning_target(&mut self, column: BlockPos) -> BlockPos {
        if let Some(rod) = self.nearest_rod(column) {
            return relative(rod, Direction::Up);
        }
        let [x, y, z] = [column.x, column.y, column.z].map(f64::from);
        let area = Aabb {
            min: [x - 3., y - 3., z - 3.],
            max: [x + 4., f64::from(self.world.max_y()) + 3., z + 4.],
        };
        let mut candidates = SmallVec::<[BlockPos; 8]>::new();
        let mut consider = |pos, bounds| {
            if intersects(&area, &bounds) && self.world.sees_sky(block_at(pos)) {
                candidates.push(block_at(pos));
            }
        };
        self.entities.visit_sections(&area, |slot| {
            if slot.is_mob()
                && let Some(bounds) = self.entities.bounds(slot)
            {
                consider(self.entities.mob(slot).pos, bounds);
            }
        });
        for player in &self.players {
            if !player.vitals.is_dead() {
                consider(player.position, player.hitbox());
            }
        }
        if candidates.is_empty() {
            column
        } else {
            candidates[self
                .world
                .block_random
                .next_int_below(candidates.len() as i32) as usize]
        }
    }

    /// Rods are rare and strikes rarer still. Search section palettes on
    /// demand, so a loaded dimension needs no index of its own.
    fn nearest_rod(&self, centre: BlockPos) -> Option<BlockPos> {
        const RADIUS: i32 = 128;
        let mut nearest = None;
        let mut best = RADIUS * RADIUS + 1;
        for cx in (centre.x - RADIUS) >> 4..=(centre.x + RADIUS) >> 4 {
            for cz in (centre.z - RADIUS) >> 4..=(centre.z + RADIUS) >> 4 {
                let Some(chunk) = self.world.loaded(ChunkPos { x: cx, z: cz }) else {
                    continue;
                };
                chunk.find_blocks(
                    centre.y - RADIUS..=centre.y + RADIUS,
                    |state| tags::block::LIGHTNING_RODS.contains(state.block().0),
                    |x, y, z| {
                        if chunk.height(0, x, z) != y + 1 {
                            return;
                        }
                        let x = cx * 16 + x as i32;
                        let z = cz * 16 + z as i32;
                        let d =
                            (centre.x - x).pow(2) + (centre.y - y).pow(2) + (centre.z - z).pow(2);
                        if d < best {
                            best = d;
                            nearest = Some(BlockPos::new(x, y, z));
                        }
                    },
                );
            }
        }
        nearest
    }

    pub(super) fn strike(&mut self, position: [f64; 3], visual: bool, cause: Option<i32>) -> i32 {
        let mut prop = Prop::new(
            Kind::Lightning { visual },
            crate::host::uuid().as_u128(),
            position,
        );
        prop.id = self.next_entity_id;
        self.next_entity_id += 1;
        let id = prop.id;
        self.install_bolt(prop, visual, cause);
        id
    }

    pub(super) fn install_bolt(&mut self, prop: Prop, visual: bool, cause: Option<i32>) -> Slot {
        let id = prop.id;
        let position = prop.pos;
        let mut random = Legacy::new(self.rng.next_u64() as i64);
        let flashes = 1 + random.next_int_below(3);
        self.bolts.push(Bolt {
            id,
            position,
            flashes,
            wait: 2,
            random,
            visual,
            cause,
            fires: 0,
            hit: SmallVec::new(),
        });
        self.entities.add_prop(prop)
    }

    pub(super) fn tick_lightning(&mut self) {
        let mut bolts = std::mem::take(&mut self.bolts);
        bolts.retain_mut(|bolt| {
            let Some(slot) = self
                .entities
                .by_id(bolt.id)
                .filter(|&s| !self.entities.removed(s))
            else {
                return false;
            };
            bolt.position = self.entities.prop(slot).pos;
            let pos = block_at(bolt.position);
            if bolt.wait == 2 {
                if !bolt.visual
                    && matches!(
                        self.world.difficulty(),
                        Difficulty::Normal | Difficulty::Hard
                    )
                {
                    bolt.fires += self.flash(pos, Some(&mut bolt.random));
                }
                self.world.game_event(
                    &self.rules,
                    glowberry_data::game_event::LIGHTNING_STRIKE,
                    bolt.position,
                    false,
                    None,
                );
                let [x, y, z] = bolt.position;
                let base = block_at([x, y - 1.0e-6, z]);
                let state = self.world.block(base);
                let mut level = blocks!(self);
                if tags::block::LIGHTNING_RODS.contains(state.block().0) {
                    strike_rod(&mut level, base, state);
                }
                crate::block::copper::strike(&mut level, base);
                let effects = level.effects;
                self.apply_effects(effects);
            }
            bolt.wait -= 1;
            if bolt.wait < 0 {
                if bolt.flashes == 0 {
                    self.lightning_criteria(bolt);
                    self.entities.discard(slot);
                    return false;
                }
                if -bolt.wait > bolt.random.next_int_below(10) {
                    bolt.wait = 1;
                    bolt.flashes -= 1;
                    if !bolt.visual {
                        bolt.fires += self.flash(pos, None);
                    }
                }
            }
            if !bolt.visual && bolt.wait >= 0 {
                self.lightning_damage(bolt);
            }
            true
        });
        if !bolts.is_empty() {
            self.bolts = bolts;
        }
    }

    fn lightning_damage(&mut self, bolt: &mut Bolt) {
        let [x, y, z] = bolt.position;
        let area = Aabb {
            min: [x - 3., y - 3., z - 3.],
            max: [x + 3., y + 9., z + 3.],
        };
        // Take the list before any conversions. A replacement can be hit
        // on the next tick of the flash, never in place of its predecessor.
        let mut victims = SmallVec::<[Slot; 8]>::new();
        self.entities.visit_sections(&area, |slot| {
            if self.entities.identity(slot).0 != bolt.id
                && self
                    .entities
                    .bounds(slot)
                    .is_some_and(|bounds| intersects(&bounds, &area))
            {
                victims.push(slot);
            }
        });
        if let Some(cause) = bolt.cause {
            // Resolve the entire flash together, before a conversion can
            // replace one of its victims or remove its equipment.
            let mut hit = SmallVec::<[i32; 8]>::new();
            hit.extend(victims.iter().map(|&slot| self.entities.identity(slot).0));
            hit.extend(
                self.players
                    .iter()
                    .filter(|p| {
                        p.game_mode != GameMode::Spectator
                            && !p.vitals.is_dead()
                            && intersects(&area, &p.hitbox())
                    })
                    .map(|p| p.entity_id),
            );
            self.channelled_lightning(cause, &hit);
        }
        for slot in victims {
            if self.entities.removed(slot) {
                continue;
            }
            let id = self.entities.identity(slot).0;
            let first = !bolt.hit.contains(&id);
            if first {
                bolt.hit.push(id);
            }
            match slot.pool() {
                CRYSTALS => {
                    self.hit_crystal(slot, None, false);
                }
                FALLING_BLOCKS => {
                    let block = self.entities.falling_block_mut(slot);
                    block.fire = block.fire.saturating_add(1);
                }
                TNT => {
                    let tnt = self.entities.tnt_mut(slot);
                    tnt.fire = tnt.fire.saturating_add(1);
                }
                BOATS | CARTS => {
                    let saved = &mut self.entities.cargo_mut(slot).saved;
                    saved.fire = saved.fire.saturating_add(1);
                    self.hurt_vehicle_contact(slot, DamageKind::LightningBolt, 5.);
                }
                ARROWS => {
                    let arrow = self.entities.arrow_mut(slot);
                    arrow.fire = arrow.fire.saturating_add(1);
                }
                ITEMS => {
                    let saved = &mut self.entities.item_mut(slot).saved;
                    saved.fire = saved.fire.saturating_add(1);
                    self.hurt_item(slot, NAME, 5.0);
                }
                ORBS => {
                    let orb = self.entities.orb_mut(slot);
                    orb.saved.fire = orb.saved.fire.saturating_add(1);
                    if orb.saved.hurt(5.0) == Some(true) {
                        orb.count = 0;
                    }
                }
                _ if slot.is_mob() => {
                    self.strike_mob(slot, first);
                }
                _ if slot.is_fixture() => {
                    let blow = self.blow_by(None, Force::Hit);
                    self.knock(slot, blow);
                }
                _ => {}
            }
        }
        for i in 0..self.players.len() {
            let player = &self.players[i];
            if player.game_mode == GameMode::Spectator
                || player.vitals.is_dead()
                || !intersects(&area, &player.hitbox())
            {
                continue;
            }
            if !bolt.hit.contains(&player.entity_id) {
                bolt.hit.push(player.entity_id);
            }
            if !player.game_mode.is_invulnerable() {
                let fire = player.projectile_fire;
                self.players[i].projectile_fire = fire.saturating_add(1);
                // Fire Protection doesn't shorten lightning's own ignition.
                if self.players[i].projectile_fire == 0 {
                    self.players[i].projectile_fire = 160;
                }
                if fire <= 0 && self.players[i].projectile_fire > 0 {
                    self.sync_player_use(i);
                }
                self.hurt(i, DamageKind::LightningBolt, 5.0);
            }
        }
    }

    fn strike_mob(&mut self, slot: Slot, first: bool) {
        let peaceful = self.world.difficulty() == Difficulty::Peaceful;
        let mob = self.entities.mob_mut(slot);
        match mob.type_id.name() {
            "minecraft:creeper" => creeper::charge(mob),
            copper::NAME if first && mob.state[0] > 0 && mob.golem().next != copper::WAXED => {
                mob.state[0] -= 1;
                mob.golem_mut().next = -1;
            }
            "minecraft:pig" if !peaceful => {
                self.convert_mob(slot, nether::ZOMBIFIED, false);
                return;
            }
            "minecraft:villager" if !peaceful => {
                // Vanilla leaves the bed occupied and the witch at sleeping height.
                self.convert_mob(slot, storm::WITCH, false);
                return;
            }
            storm::MOOSHROOM => {
                if first {
                    mob.variant ^= 1;
                    mob.sync.dirty = true;
                    let pos = mob.pos;
                    if !mob.flags.silent() {
                        self.entity_sound("minecraft:entity.mooshroom.convert", pos, 2.0, 1.0);
                    }
                }
                return;
            }
            _ => {}
        }
        mob.fire = mob.fire.saturating_add(1);
        if mob.fire == 0 {
            mob.ignite(160);
        }
        mob.sync.dirty = true;
        self.damage_mob(
            slot,
            5.0,
            DamageKind::LightningBolt.registry_name(),
            None,
            0,
            false,
        );
    }

    fn flash(&mut self, pos: BlockPos, scatter: Option<&mut Legacy>) -> u8 {
        let mut level = blocks!(self);
        if !level.can_spread_fire(pos) {
            return 0;
        }
        let mut fires = 0;
        let mut light = |at| {
            let target = level.block(at);
            if target != glowberry_data::block::VOID_AIR
                && target.data().is_air()
                && let Some(state) = burning_at(&level, at)
            {
                fires += u8::from(level.set_block(at, state, flags::DEFAULT));
            }
        };
        light(pos);
        if let Some(random) = scatter {
            for _ in 0..4 {
                let mut offset = || random.next_int_below(3) - 1;
                light(BlockPos::new(
                    pos.x + offset(),
                    pos.y + offset(),
                    pos.z + offset(),
                ));
            }
        }
        let effects = level.effects;
        self.apply_effects(effects);
        fires
    }
}
