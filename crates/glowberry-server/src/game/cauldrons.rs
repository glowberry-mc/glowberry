//! Contact with block interiors, including cauldron contents and berry bushes.

use std::sync::LazyLock;

use glowberry_data::{Aabb, SyncedRegistry, TagKey};
use glowberry_protocol::{
    encode,
    item::{Component, ComponentType, ComponentValue, ItemStack},
    packets::{
        block::BlockPos,
        play::{self, EntityData},
    },
};

use super::{Game, effects::Living, ray::Ray};
use crate::{
    block::{BlockWorld, InsideAction},
    enchantments::damage_tag,
    entity::{BOATS, ITEMS, Slot, mob::block_at, physics},
    vitals::DamageKind,
    world::{World, chunk::ChunkPos},
};
use smallvec::SmallVec;

const LAVA_FIRE_TICKS: i16 = 15 * 20;

const CONTACT_INSET: f64 = 1.0e-5;

type LowerWater = fn(&mut BlockWorld<'_>, BlockPos);

#[derive(Clone, Copy)]
enum Contact {
    Body {
        burning: bool,
    },
    /// A body that finds lava itself instead of on the way through it.
    Lava {
        burning: bool,
    },
    Projectile,
    Portals,
}

#[derive(Default)]
struct BlockContact {
    water: SmallVec<[(BlockPos, LowerWater); 4]>,
    portal: Option<BlockPos>,
    lava_hits: usize,
    bush: bool,
    wither: bool,
    prickly: bool,
    damage: SmallVec<[(DamageKind, f32); 2]>,
}

impl BlockContact {
    fn ignites(&self) -> bool {
        self.damage
            .iter()
            .any(|&(kind, _)| kind == DamageKind::InFire)
    }

    fn scratches(&self, movement: [f64; 3]) -> bool {
        self.prickly && (movement[0].abs() >= 0.003 || movement[2].abs() >= 0.003)
    }
}

impl World {
    pub(crate) fn in_berry_bush(&self, bounds: Aabb) -> bool {
        self.block_contact(bounds, false).bush
    }

    fn block_contact(&self, bounds: Aabb, burning: bool) -> BlockContact {
        self.stationary_contact(bounds, Contact::Body { burning })
    }

    fn stationary_contact(&self, bounds: Aabb, kind: Contact) -> BlockContact {
        let mut contact = BlockContact::default();
        self.scan_block_contact(bounds, None, kind, &mut contact, |shape| {
            (0..3).all(|axis| {
                bounds.min[axis] + CONTACT_INSET < shape.max[axis]
                    && bounds.max[axis] - CONTACT_INSET > shape.min[axis]
            })
        });
        contact
    }

    fn scan_block_contact(
        &self,
        bounds: Aabb,
        previous: Option<([i32; 3], [i32; 3])>,
        kind: Contact,
        contact: &mut BlockContact,
        overlaps: impl Fn(Aabb) -> bool,
    ) -> ([i32; 3], [i32; 3]) {
        let min = bounds.min.map(|v| (v + CONTACT_INSET).floor() as i32);
        let max = bounds.max.map(|v| (v - CONTACT_INSET).floor() as i32);
        for y in min[1]..=max[1] {
            for z in min[2]..=max[2] {
                for x in min[0]..=max[0] {
                    // Consecutive spans overlap. Each cell deals damage once
                    // even when a fast drop traverses several spans.
                    if previous.is_some_and(|(lo, hi)| {
                        [x, y, z]
                            .into_iter()
                            .enumerate()
                            .all(|(i, cell)| (lo[i]..=hi[i]).contains(&cell))
                    }) {
                        continue;
                    }
                    let pos = BlockPos::new(x, y, z);
                    let state = self.block(pos);
                    if contact.portal.is_none()
                        && let Some(shape) = super::portals::pane(state, pos)
                        && overlaps(shape)
                    {
                        contact.portal = Some(pos);
                    }
                    if matches!(kind, Contact::Portals) {
                        if contact.portal.is_some() {
                            return (min, max);
                        }
                        continue;
                    }
                    if matches!(kind, Contact::Projectile | Contact::Lava { .. })
                        && physics::is_lava(state)
                        && let Some((surface, _)) = physics::fluid_at(self, pos)
                        && overlaps(Aabb {
                            min: [x, y, z].map(f64::from),
                            max: [f64::from(x) + 1., surface, f64::from(z) + 1.],
                        })
                    {
                        contact.lava_hits += 1;
                    }
                    let Some(mut effect) = self
                        .block_rules
                        .behaviour(state)
                        .interior_effect
                        .and_then(|effect| effect(state))
                    else {
                        continue;
                    };
                    if matches!(
                        kind,
                        Contact::Body { burning: false } | Contact::Lava { burning: false }
                    ) && matches!(effect.action, InsideAction::Extinguish(_))
                    {
                        continue;
                    }
                    // A projectile can overlap the contents from outside
                    // the wall before its centre hits the cauldron.
                    if matches!(kind, Contact::Projectile)
                        && matches!(effect.action, InsideAction::Extinguish(_))
                    {
                        for axis in [0, 2] {
                            effect.shape.min[axis] = 0.;
                            effect.shape.max[axis] = 1.;
                        }
                    }
                    let origin = [x, y, z].map(f64::from);
                    if !overlaps(Aabb {
                        min: std::array::from_fn(|axis| origin[axis] + effect.shape.min[axis]),
                        max: std::array::from_fn(|axis| origin[axis] + effect.shape.max[axis]),
                    }) {
                        continue;
                    }
                    match effect.action {
                        InsideAction::Damage(kind, amount) => contact.damage.push((kind, amount)),
                        InsideAction::Lava => contact.lava_hits += 1,
                        InsideAction::Wither => contact.wither = true,
                        InsideAction::BerryBush { prickly } => {
                            contact.bush = true;
                            contact.prickly |= prickly;
                        }
                        InsideAction::MeltOnShot(_) if !matches!(kind, Contact::Projectile) => {}
                        InsideAction::MeltOnShot(lower) | InsideAction::Extinguish(lower) => {
                            if !contact.water.iter().any(|&(at, _)| at == pos) {
                                contact.water.push((pos, lower));
                            }
                        }
                    }
                }
            }
        }
        (min, max)
    }

    fn swept_block_contact(
        &self,
        kind: Contact,
        bounds: Aabb,
        from: [f64; 3],
        to: [f64; 3],
    ) -> BlockContact {
        if from == to {
            return self.stationary_contact(bounds, kind);
        }
        let motion: [f64; 3] = std::array::from_fn(|axis| to[axis] - from[axis]);
        // Scan one short stretch at a time so a long diagonal does not visit
        // the entire box between its two ends.
        let steps = motion.into_iter().map(f64::abs).fold(0.0, f64::max).ceil() as u32;
        let path = Ray::between(from, to);
        let mut contact = BlockContact::default();
        let mut previous = None;
        for step in 0..steps {
            let start = 1.0 - f64::from(step) / f64::from(steps);
            let end = 1.0 - f64::from(step + 1) / f64::from(steps);
            let span = Aabb {
                min: std::array::from_fn(|axis| {
                    bounds.min[axis] - (motion[axis] * start).max(motion[axis] * end)
                }),
                max: std::array::from_fn(|axis| {
                    bounds.max[axis] - (motion[axis] * start).min(motion[axis] * end)
                }),
            };
            let cells = self.scan_block_contact(span, previous, kind, &mut contact, |shape| {
                path.intersects(&Aabb {
                    min: std::array::from_fn(|axis| {
                        shape.min[axis] - (bounds.max[axis] - to[axis]) + CONTACT_INSET
                    }),
                    max: std::array::from_fn(|axis| {
                        shape.max[axis] - (bounds.min[axis] - to[axis]) - CONTACT_INSET
                    }),
                })
            });
            previous = Some(cells);
        }
        contact
    }
}

impl Game {
    fn use_cauldron_water(&mut self, contact: BlockContact, player: Option<usize>) {
        for (at, lower) in contact.water {
            if player.is_some_and(|index| self.spawn_protects(index, at)) {
                continue;
            }
            let mut level = blocks!(self);
            lower(&mut level, at);
            let effects = level.effects;
            self.apply_effects(effects);
        }
    }

    pub(super) fn cauldron_extinguish_sound(&mut self, pos: [f64; 3], category: i32) {
        let pitch = 1.6 + (self.rng.next_f32() - self.rng.next_f32()) * 0.4;
        self.entity_sound_from(
            "minecraft:entity.generic.extinguish_fire",
            pos,
            0.7,
            pitch,
            category,
        );
    }

    /// Something burns up in lava.
    pub(super) fn lava_sound(&mut self, pos: [f64; 3], category: i32) {
        let pitch = 2.0 + self.rng.next_f32() * 0.4;
        self.entity_sound_from("minecraft:entity.generic.burn", pos, 0.4, pitch, category);
    }

    fn rose_contact(&mut self, target: Living) {
        use crate::effects::{Effect, EffectId};
        if self.world.difficulty() != glowberry_anvil::Difficulty::Peaceful {
            self.add_effect(
                target,
                Effect::new(EffectId::named("minecraft:wither").unwrap(), 40, 0, true),
            );
        }
    }

    pub(super) fn tick_player_contact(&mut self, index: usize) {
        let player = &self.players[index];
        if player.vitals.is_dead() {
            return;
        }
        let burning = player.projectile_fire > 0;
        let pos = player.position;
        let contact = self
            .world
            .stationary_contact(player.hitbox(), Contact::Lava { burning });
        let invulnerable = player.game_mode.is_invulnerable();
        let moved = player.known_movement;
        if contact.wither && !invulnerable {
            self.rose_contact(Living::Player(index));
        }
        // The client already slowed its movement before reporting its position.
        if contact.bush {
            self.players[index].vitals.fall_distance = 0.0;
            if contact.scratches(moved) {
                self.hurt(index, DamageKind::SweetBerryBush, 1.0);
            }
        }
        if self.players[index].vitals.is_dead() {
            return;
        }
        // A dry player's negative timer counts up to ignition. Once lit,
        // contact replaces the tick just spent and sometimes adds one more.
        if contact.ignites() {
            let fire = &mut self.players[index].projectile_fire;
            if *fire < 0 {
                *fire += 1;
            } else if *fire > 0 {
                *fire = fire.saturating_add(1 + self.rng.below(2) as i16);
            }
            if self.players[index].projectile_fire == 0 {
                self.set_player_alight(index, 160);
            }
        } else if contact.lava_hits == 0 && !burning {
            self.players[index].extinguish();
        }
        for &(kind, amount) in &contact.damage {
            self.hurt(index, kind, amount);
            if self.players[index].vitals.is_dead() {
                return;
            }
        }
        if !contact.water.is_empty() {
            self.use_cauldron_water(contact, Some(index));
            self.players[index].extinguish();
            self.cauldron_extinguish_sound(pos, 7);
        } else if contact.lava_hits > 0 {
            self.set_player_alight(index, LAVA_FIRE_TICKS);
            if self.hurt_from(index, DamageKind::Lava, 4.0, None) {
                self.lava_sound(pos, 7);
            }
        }
        let player = &mut self.players[index];
        if player.projectile_fire > 0 {
            if player.motion.wet()
                || player.in_rain(&self.world)
                || super::effects::in_powder_snow(&self.world, player.hitbox())
            {
                player.extinguish();
            } else if invulnerable {
                player.projectile_fire = 1;
            }
        }
    }

    pub(super) fn tick_mob_contact(&mut self, slot: Slot, before: [f64; 3]) {
        let mob = self.entities.mob(slot);
        if mob.health <= 0.0 {
            return;
        }
        let (pos, silent) = (mob.pos, mob.flags.silent());
        let category = mob.sound_source();
        let contact = self.world.block_contact(mob.bbox(), mob.fire > 0);
        let fire_immune = mob.ty.hooks.fire_immune;
        let bush = contact.bush && !mob.ty.hooks.ignores_bushes;
        self.entity_portal(slot, contact.portal);
        if contact.wither && !self.entities.mob(slot).flags.invulnerable() {
            self.rose_contact(Living::Mob(slot));
        }
        if bush {
            self.entities.mob_mut(slot).touch_bush();
            if contact.scratches(std::array::from_fn(|i| pos[i] - before[i])) {
                self.damage_mob(
                    slot,
                    1.0,
                    DamageKind::SweetBerryBush.registry_name(),
                    None,
                    0,
                    false,
                );
            }
        }
        for &(kind, amount) in &contact.damage {
            if kind == DamageKind::InFire && !fire_immune {
                self.entities.mob_mut(slot).ignite(160);
            }
            self.damage_mob(slot, amount, kind.registry_name(), None, 0, false);
        }
        if !contact.water.is_empty() {
            self.use_cauldron_water(contact, None);
            let mob = self.entities.mob_mut(slot);
            mob.fire = 0;
            mob.sync.dirty = true;
            self.cauldron_extinguish_sound(pos, category);
        } else if self.entities.mob(slot).fire > 0
            && super::effects::in_powder_snow(&self.world, self.entities.mob(slot).bbox())
        {
            let mob = self.entities.mob_mut(slot);
            mob.fire = 0;
            mob.sync.dirty = true;
        } else if contact.lava_hits > 0 && !fire_immune {
            self.entities.mob_mut(slot).ignite(LAVA_FIRE_TICKS);
            if self.damage_mob(slot, 4.0, DamageKind::Lava.registry_name(), None, 0, false)
                && !silent
            {
                self.lava_sound(pos, category);
            }
        }
    }

    pub(super) fn tick_stand_contact(&mut self, slot: Slot) {
        let stand = self.entities.stand(slot);
        if stand.removed() || stand.health <= 0.0 {
            return;
        }
        let pos = stand.pos;
        let burning = stand.fire > 0;
        let contact = self
            .world
            .stationary_contact(stand.bounds(), Contact::Lava { burning });
        self.entity_portal(slot, contact.portal);
        if contact.wither
            && !self
                .entities
                .stand(slot)
                .is(crate::entity::stand::Flags::INVULNERABLE)
        {
            self.rose_contact(Living::Stand(slot));
        }
        for &(kind, amount) in &contact.damage {
            if kind == DamageKind::InFire {
                self.entities.stand_mut(slot).ignite(160);
            }
            self.damage_stand(slot, amount, kind, Default::default());
        }
        if self.entities.stand(slot).removed() {
            return;
        }
        if !contact.water.is_empty() {
            self.use_cauldron_water(contact, None);
            self.entities.stand_mut(slot).set_fire(0);
            self.cauldron_extinguish_sound(pos, 6);
        } else if contact.lava_hits > 0 {
            self.entities.stand_mut(slot).ignite(LAVA_FIRE_TICKS);
        }
    }

    // Even a shot that cannot change the contents goes out on contact.
    fn douse_contact(&mut self, mut contact: BlockContact, owner: u128) {
        contact
            .water
            .retain(|(at, _)| self.shot_permissions(owner, *at).may_interact);
        self.use_cauldron_water(contact, None);
    }

    /// The last stretch ends at impact, before the shot backs out or disappears.
    pub(super) fn douse_shot(
        &mut self,
        owner: u128,
        bounds: Aabb,
        from: [f64; 3],
        to: [f64; 3],
    ) -> bool {
        let contact = self
            .world
            .swept_block_contact(Contact::Projectile, bounds, from, to);
        if contact.water.is_empty() {
            return false;
        }
        self.douse_contact(contact, owner);
        true
    }

    pub(super) fn arrow_contact(&mut self, slot: Slot, before: [f64; 3]) -> Option<BlockPos> {
        let arrow = self.entities.arrow(slot);
        let previous = arrow.fire;
        let burning = previous > 0;
        let owner = arrow.owner;
        let pos = arrow.pos;
        let contact =
            self.world
                .swept_block_contact(Contact::Projectile, arrow.hitbox(), before, pos);
        let portal = contact.portal;
        let fire = if burning && !contact.water.is_empty() {
            self.douse_contact(contact, owner);
            self.cauldron_extinguish_sound(pos, 6);
            0
        } else if contact.lava_hits > 0 {
            previous.max(LAVA_FIRE_TICKS)
        } else if contact.ignites() {
            previous.max(160)
        } else {
            return portal;
        };
        let arrow = self.entities.arrow_mut(slot);
        arrow.fire = fire;
        arrow.changed |= burning != (fire > 0);
        portal
    }

    /// A damaged drop sends a vibration even on its last hit. Orbs stay quiet.
    pub(crate) fn hurt_item(&mut self, slot: Slot, kind: &str, amount: f32, bypass: bool) -> bool {
        self.hurt_item_at(slot, kind, amount, bypass, self.entities.item(slot).pos)
    }

    fn hurt_item_at(
        &mut self,
        slot: Slot,
        kind: &str,
        amount: f32,
        bypass: bool,
        at: [f64; 3],
    ) -> bool {
        let item = self.entities.item_mut(slot);
        if item.removed || item_resists(&item.stack, kind) {
            return false;
        }
        let Some(dead) = item.saved.hurt(amount, bypass) else {
            return false;
        };
        item.removed = dead;
        self.world.caused_event(
            &self.rules,
            glowberry_data::game_event::ENTITY_DAMAGE,
            at,
            false,
            Default::default(),
        );
        true
    }

    /// Items and orbs have no hurt cooldown. A burning tick precedes
    /// movement contact, so a drop can take both hits on the same turn.
    /// Returns whether it lived long enough to land, even if contact killed it.
    pub(super) fn tick_drop_contact(&mut self, slot: Slot, before: [f64; 3]) -> bool {
        let item = slot.pool() == ITEMS;
        let (id, pos, bounds, saved) = if item {
            let drop = self.entities.item(slot);
            if drop.removed
                || !self
                    .world
                    .has_entity_chunk(ChunkPos::containing(drop.pos[0], drop.pos[2]))
            {
                return true;
            }
            (drop.id, drop.pos, drop.bbox(), &drop.saved)
        } else {
            let orb = self.entities.orb(slot);
            if orb.count <= 0 {
                return true;
            }
            (orb.id, orb.pos, orb.hitbox(), &orb.saved)
        };
        let old = saved.fire;
        let visible = saved.fire_visible;
        let kind = Contact::Lava { burning: old > 0 };
        let contact = self.world.swept_block_contact(kind, bounds, before, pos);
        self.entity_portal(slot, contact.portal);
        if old == 0 && !visible && contact.lava_hits == 0 && contact.damage.is_empty() {
            return true;
        }
        let mut fire = old;
        if old > 0 {
            if old % 20 == 0
                && (contact.lava_hits == 0 || physics::fluid_over(&self.world, pos) != Some(false))
            {
                if item {
                    self.hurt_item_at(slot, DamageKind::OnFire.registry_name(), 1., false, before);
                    if self.entities.item(slot).removed {
                        return false;
                    }
                } else {
                    self.hurt_drop(slot, DamageKind::OnFire, 1., false);
                }
            }
            fire -= 1;
        }
        let burning = fire > 0;
        let immune = (contact.lava_hits > 0 || contact.ignites())
            && item
            && item_resists(&self.entities.item(slot).stack, "minecraft:in_fire");
        for &(kind, amount) in &contact.damage {
            match kind {
                DamageKind::InFire if !immune => fire = fire.max(160),
                DamageKind::Cactus => {}
                _ => continue,
            }
            self.hurt_drop(slot, kind, amount, false);
        }
        if contact.lava_hits > 0 && !immune {
            fire = fire.max(LAVA_FIRE_TICKS);
            for _ in 0..contact.lava_hits {
                if self.hurt_drop(slot, DamageKind::Lava, 4., false)
                    && (!item
                        || self.entities.item(slot).removed
                        || self.entities.item(slot).age % 10 == 0)
                {
                    self.lava_sound(pos, 8);
                }
            }
        }
        if self.entities.removed(slot) {
            return true;
        }
        fire = self.douse_body(contact, pos, fire, 8);
        let saved = if item {
            &mut self.entities.item_mut(slot).saved
        } else {
            &mut self.entities.orb_mut(slot).saved
        };
        saved.fire = fire;
        saved.fire_visible = burning;
        if visible != burning {
            self.sync_contact_fire(id, burning);
        }
        true
    }

    pub(super) fn hurt_drop(
        &mut self,
        slot: Slot,
        kind: DamageKind,
        amount: f32,
        bypass: bool,
    ) -> bool {
        if slot.pool() == ITEMS {
            return self.hurt_item(slot, kind.registry_name(), amount, bypass);
        }
        let orb = self.entities.orb_mut(slot);
        if orb.count <= 0 {
            return false;
        }
        let Some(dead) = orb.saved.hurt(amount, bypass) else {
            return false;
        };
        if dead {
            orb.count = 0;
        }
        true
    }

    pub(super) fn falling_contact(&mut self, slot: Slot) {
        let block = self.entities.falling_block_mut(slot);
        let contact = self
            .world
            .stationary_contact(block.bounds(), Contact::Lava { burning: false });
        if contact.lava_hits > 0 {
            block.fire = block.fire.max(LAVA_FIRE_TICKS);
        } else if contact.ignites() {
            block.fire = block.fire.max(160);
        }
    }

    pub(super) fn crystal_contact(&mut self, slot: Slot) {
        let Some(bounds) = self.entities.bounds(slot) else {
            return;
        };
        let crystal = self.entities.crystal_mut(slot);
        let contact = physics::BlockContact::stationary(&self.world, bounds, &mut crystal.velocity);
        self.bubble_particles(contact.surfaces);
        let contact = self.world.block_contact(bounds, false);
        if contact
            .damage
            .iter()
            .any(|&(kind, _)| kind == DamageKind::Cactus)
        {
            self.hit_crystal(slot, None, false);
        } else {
            self.entity_portal(
                slot,
                contact
                    .portal
                    .filter(|&at| self.world.block(at) == glowberry_data::block::END_GATEWAY),
            );
        }
    }

    pub(super) fn hurt_vehicle_contact(
        &mut self,
        slot: Slot,
        kind: DamageKind,
        amount: f32,
    ) -> bool {
        let (_, _, pos) = self.entities.identity(slot);
        if self.entities.removed(slot) || self.entities.cargo(slot).saved.invulnerable() {
            return false;
        }
        self.world.game_event(
            &self.rules,
            glowberry_data::game_event::ENTITY_DAMAGE,
            pos,
            false,
            None,
        );
        if slot.pool() == BOATS {
            self.hurt_boat(slot, amount, super::boats::VehicleHit::Normal)
        } else {
            self.hurt_cart(
                slot,
                amount,
                super::boats::VehicleHit::Normal,
                matches!(kind, DamageKind::InFire | DamageKind::Lava),
            )
        }
    }

    /// Boats advance the burn clock. Carts retain the saved timer without
    /// taking periodic fire damage. Both process block interiors twice.
    pub(super) fn vehicle_contact(&mut self, slot: Slot) -> bool {
        let (id, _, pos) = self.entities.identity(slot);
        let boat = slot.pool() == BOATS;
        let saved = &self.entities.cargo(slot).saved;
        let mut fire = saved.fire;
        let visible = saved.fire_visible;
        let contact = self.world.stationary_contact(
            self.entities.bounds(slot).unwrap(),
            Contact::Lava { burning: fire > 0 },
        );
        if boat && fire > 0 {
            if fire % 20 == 0 && contact.lava_hits == 0 {
                self.hurt_vehicle_contact(slot, DamageKind::OnFire, 1.);
            }
            fire -= 1;
        }
        let burning = boat && fire > 0;
        for _ in 0..2 {
            for &(kind, amount) in &contact.damage {
                match kind {
                    DamageKind::InFire => fire = fire.max(160),
                    DamageKind::Cactus => {}
                    _ => continue,
                }
                self.hurt_vehicle_contact(slot, kind, amount);
                if self.entities.removed(slot) {
                    return true;
                }
            }
        }
        if contact.lava_hits > 0 {
            fire = fire.max(LAVA_FIRE_TICKS);
            // A cart also checks the fluid on its own movement pass.
            for _ in 0..if boat { 2 } else { 3 } {
                if self.hurt_vehicle_contact(slot, DamageKind::Lava, 4.)
                    || self.entities.removed(slot)
                {
                    self.lava_sound(pos, 6);
                }
            }
        }
        if self.entities.removed(slot) {
            return true;
        }
        fire = self.douse_body(contact, pos, fire, 6);
        let saved = &mut self.entities.cargo_mut(slot).saved;
        saved.fire = fire;
        saved.fire_visible = burning;
        if visible != burning {
            self.sync_contact_fire(id, burning);
        }
        false
    }

    pub(super) fn tick_moving_portal(&mut self, slot: Slot, before: [f64; 3]) -> bool {
        if let Some(bounds) = self.entities.bounds(slot) {
            let pos = self.entities.identity(slot).2;
            let section = |v: f64| (v.floor() as i32) >> 4;
            let low: [i32; 3] =
                std::array::from_fn(|i| section(bounds.min[i] + (before[i] - pos[i]).min(0.)));
            let high: [i32; 3] =
                std::array::from_fn(|i| section(bounds.max[i] + (before[i] - pos[i]).max(0.)));
            let nearby = (low[0]..=high[0]).any(|x| {
                (low[2]..=high[2]).any(|z| {
                    self.world
                        .loaded(ChunkPos { x, z })
                        .is_some_and(|c| c.has_portals(low[1], high[1]))
                })
            });
            let entry = if nearby {
                self.world
                    .swept_block_contact(Contact::Portals, bounds, before, pos)
                    .portal
            } else {
                None
            };
            return self.entity_portal(slot, entry);
        }
        false
    }

    fn douse_body(
        &mut self,
        contact: BlockContact,
        pos: [f64; 3],
        fire: i16,
        category: i32,
    ) -> i16 {
        if !contact.water.is_empty() {
            self.use_cauldron_water(contact, None);
        } else if fire <= 0
            || !(physics::in_water(&self.world, pos) || self.world.rains_at(block_at(pos)))
        {
            return fire;
        }
        self.cauldron_extinguish_sound(pos, category);
        0
    }

    fn sync_contact_fire(&self, id: i32, burning: bool) {
        self.broadcast_entity(
            id,
            encode(&play::SetEntityData {
                entity_id: id,
                values: &[(
                    play::ENTITY_SHARED_FLAGS,
                    EntityData::Byte(u8::from(burning)),
                )],
            }),
        );
    }
}

pub(super) fn item_resists(stack: &ItemStack, damage: &str) -> bool {
    static DAMAGE_RESISTANT: LazyLock<ComponentType> =
        LazyLock::new(|| ComponentType::from_name("minecraft:damage_resistant").unwrap());
    match stack.patch().and_then(|patch| patch.get(*DAMAGE_RESISTANT)) {
        None => stack
            .item()
            .damage_resistance()
            .is_some_and(|tag| damage_tag(damage, tag)),
        Some(Some(Component::Other(ComponentValue::RegistryTag(tag)))) => {
            TagKey::lookup("minecraft:damage_type", tag).is_some_and(|tag| damage_tag(damage, tag))
        }
        Some(Some(Component::Other(ComponentValue::RegistryList(ids)))) => {
            static DAMAGE_TYPES: LazyLock<&SyncedRegistry> =
                LazyLock::new(|| SyncedRegistry::get("minecraft:damage_type").unwrap());
            DAMAGE_TYPES.id_of(damage).is_some_and(|id| {
                ids.iter()
                    .any(|value| matches!(value, ComponentValue::VarInt(raw) if *raw as u32 == id))
            })
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests;
