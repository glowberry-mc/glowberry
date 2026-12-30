//! Shared blast simulation. Read the terrain for both rays and exposure
//! before writing any blocks so victims are shielded by walls that break.

use std::collections::HashSet;

use glowberry_data::{Aabb, BlockId, SoundEventId, StaticRegistry, block, tags};
use glowberry_protocol::{
    encode,
    item::ItemStack,
    packets::{
        block::BlockPos,
        play::{Explode, GameMode},
    },
};

use smallvec::SmallVec;

use super::{Game, fixtures::Force, projectiles::HitSource, ray::Ray};
use crate::game::tables::{Cast, Stage, Who};
use crate::{
    block::{BlockView, Effect, flags},
    block_entity::{BlockEntityData, StorageKind},
    entity::{
        ITEMS, ORBS, Slot, TNT,
        item::HEIGHT as ITEM_HEIGHT,
        mob::{Mob, block_at},
        stacks_merge,
    },
    loot::{self, Breaking},
    vitals::DamageKind,
    world::chunk::{HEIGHT, MIN_Y},
};

#[derive(Clone, Copy)]
#[allow(dead_code)] // Shared with future non-griefing blast sources.
pub(super) enum Interaction {
    Keep,
    Wind,
    /// A breeze's charge, which `mob_griefing` keeps from moving blocks.
    Gust,
    Charged,
    WindBurst(f32),
    RespawnBlock {
        water: bool,
    },
    Mob,
    BlueSkull,
    Tnt,
    PrimedCart,
    Crystal,
}

#[derive(Clone, Copy)]
pub(super) struct Source {
    pub entity_id: i32,
    pub cause_id: Option<i32>,
    pub silent: bool,
}

pub(super) struct Explosion {
    pub centre: [f64; 3],
    pub power: f32,
    pub fire: bool,
    pub interaction: Interaction,
    pub source: Option<Source>,
}

const EXPLOSION_RESISTANCE: &str = "minecraft:explosion_knockback_resistance";

impl Explosion {
    fn is_wind(&self) -> bool {
        matches!(
            self.interaction,
            Interaction::Wind
                | Interaction::Gust
                | Interaction::Charged
                | Interaction::WindBurst(_)
        )
    }

    pub(super) fn respawn_block(
        level: &BlockView<'_>,
        pos: BlockPos,
        state: glowberry_data::BlockState,
    ) -> Option<Self> {
        use crate::block::{HORIZONTAL, relative};
        use glowberry_data::property::Direction;
        if state.block() == block::STRAW_BED.block() {
            return None;
        }
        let fluid = |at| level.block(at).data().fluid;
        let water = state.block() == block::RESPAWN_ANCHOR.block()
            && (fluid(relative(pos, Direction::Up)).is_water()
                || HORIZONTAL.into_iter().any(|dir| {
                    let side = relative(pos, dir);
                    let neighbour = fluid(side);
                    neighbour.is_water()
                        && (neighbour.is_source()
                            // A flow with water beneath it continues down the column.
                            || neighbour.amount() > 1
                                && !fluid(relative(side, Direction::Down)).is_water())
                }));
        Some(Self {
            centre: [pos.x, pos.y, pos.z].map(|v| f64::from(v) + 0.5),
            power: 5.0,
            fire: true,
            interaction: Interaction::RespawnBlock { water },
            source: None,
        })
    }

    pub fn mob(mob: &Mob, power: f32) -> Self {
        Self {
            centre: mob.pos,
            power,
            fire: false,
            interaction: Interaction::Mob,
            source: Some(Source {
                entity_id: mob.id,
                cause_id: Some(mob.id),
                silent: mob.flags.silent(),
            }),
        }
    }
}

/// Buffers are empty on an idle world and retain capacity between blasts.
#[derive(Default)]
pub(super) struct Scratch {
    reached: HashSet<BlockPos>,
    positions: Vec<BlockPos>,
    drops: Vec<(BlockPos, ItemStack)>,
    effects: Vec<Effect>,
    victims: Vec<Slot>,
}

impl Game {
    pub(super) fn explode(&mut self, blast: Explosion) {
        if !blast.power.is_finite() || !blast.centre.iter().all(|v| v.is_finite()) {
            return;
        }
        let before = self.world.blame(Default::default());
        if blast.source.is_some() {
            self.world.blame(before);
        }
        self.world.game_event(
            &self.rules,
            glowberry_data::game_event::EXPLODE,
            blast.centre,
            false,
            None,
        );
        self.world.blame(before);
        #[cfg(test)]
        if let Some(trace) = &mut self.world.trace {
            trace.push(crate::world::Traced::Explosion(blast.centre, blast.power));
        }
        let rules = self.world.game_rules();
        let griefing = rules.get_bool("minecraft:mob_griefing", true);
        let wind = blast.is_wind();
        let decay = match blast.interaction {
            Interaction::Keep
            | Interaction::Wind
            | Interaction::Gust
            | Interaction::Charged
            | Interaction::WindBurst(_) => None,
            Interaction::RespawnBlock { .. } | Interaction::Crystal => {
                Some(rules.get_bool("minecraft:block_explosion_drop_decay", true))
            }
            Interaction::Mob | Interaction::BlueSkull if griefing => {
                Some(rules.get_bool("minecraft:mob_explosion_drop_decay", true))
            }
            Interaction::Mob | Interaction::BlueSkull => None,
            Interaction::Tnt | Interaction::PrimedCart => {
                Some(rules.get_bool("minecraft:tnt_explosion_drop_decay", false))
            }
        };
        let drops_enabled = rules.get_bool("minecraft:block_drops", true);
        let mut scratch = std::mem::take(&mut self.explosion);
        blast.trace_blocks(&self.world, || self.rng.next_f32(), &mut scratch.reached);
        let block_count = scratch.reached.len() as i32;
        self.blast_entities(
            &blast,
            wind || griefing || decay.is_some(),
            &mut scratch.victims,
        );

        if decay.is_some() || blast.fire || wind {
            scratch.positions.extend(scratch.reached.drain());
        } else {
            scratch.reached.clear();
        }
        if decay.is_some() || wind {
            for end in (1..scratch.positions.len()).rev() {
                let other = self.rng.below(end as u32 + 1) as usize;
                scratch.positions.swap(end, other);
            }
        }
        if matches!(blast.interaction, Interaction::Gust) && !griefing {
            scratch.positions.clear();
        }
        if wind {
            let mut level = blocks!(self);
            for &pos in &scratch.positions {
                crate::block::wind_burst(&mut level, pos);
            }
            let effects = level.effects;
            self.apply_effects(effects);
        } else if let Some(decay) = decay {
            let radius = decay.then_some(blast.power);
            for &pos in &scratch.positions {
                self.blast_block(
                    pos,
                    radius,
                    drops_enabled,
                    blast.source,
                    &mut scratch.drops,
                    &mut scratch.effects,
                );
            }
            for (pos, stack) in scratch.drops.drain(..) {
                self.spawn_block_drop(pos, stack);
            }
        }
        if blast.fire {
            self.light_blast_fires(&scratch.positions, &mut scratch.effects);
        }
        scratch.positions.clear();
        self.send_explosion(&blast, block_count, decay.is_some());
        self.explosion = scratch;
    }

    pub(crate) fn creeper_head(&mut self, killer: Slot, victim: Slot, kind: DamageKind) {
        use crate::entity::mob::vanilla::creeper;

        if !creeper::can_take_head(self.entities.mob(killer)) {
            return;
        }
        let mob = self.entities.mob(victim);
        let pos = mob.pos;
        let stacks = loot::entity_roll(
            &mut self.world,
            "minecraft:charged_creeper/root",
            mob,
            Stage::when(|| {
                let cast = Cast::around(&self.players, &self.entities);
                let by = Some(Who::Slot(&self.entities, killer));
                Stage::new(Cast {
                    attacker: by,
                    direct: by,
                    damage: Some(kind),
                    ..cast.by(Who::Slot(&self.entities, victim))
                })
            }),
        );
        if !stacks.is_empty() {
            creeper::took_head(self.entities.mob_mut(killer));
            for stack in stacks {
                self.mob_drop(pos, stack);
            }
        }
    }

    fn blast_entities(&mut self, blast: &Explosion, affect_items: bool, victims: &mut Vec<Slot>) {
        if blast.power < 1.0e-5 {
            return;
        }
        let wind = blast.is_wind();
        let cause = blast.source.and_then(|source| source.cause_id);
        let kind = if matches!(blast.interaction, Interaction::RespawnBlock { .. }) {
            DamageKind::BadRespawnPoint
        } else if cause.is_some() {
            DamageKind::PlayerExplosion
        } else {
            DamageKind::Explosion
        };
        let attacker = cause.map(|id| (id, blast.centre));
        let reach = f64::from(blast.power * 2.0) + 1.0;
        let area = Aabb {
            min: blast.centre.map(|coordinate| (coordinate - reach).floor()),
            max: blast.centre.map(|coordinate| (coordinate + reach).floor()),
        };
        // Snapshot before damage can spawn fresh drops and orbs in these sections.
        self.entities
            .visit_sections(&area, |slot| victims.push(slot));
        // Merge players into the section walk, as for a boxed selector.
        // Keep the initial order, but resolve each victim again after earlier hits.
        let section = |pos: [f64; 3]| {
            let [x, y, z] = pos.map(|v| (v.floor() as i32) >> 4);
            [x, z, y]
        };
        let mut players = SmallVec::<[_; 4]>::new();
        for (index, player) in self.players.iter().enumerate() {
            if player.game_mode != GameMode::Spectator
                && !player.vitals.is_dead()
                && !blast
                    .source
                    .is_some_and(|source| source.entity_id == player.entity_id)
                && blast.distance(player.position) <= 1.0
            {
                players.push((section(player.position), index, player.conn));
            }
        }
        players.sort_unstable();
        let mut players = players.into_iter().peekable();
        for slot in victims.drain(..) {
            let (id, _, mut pos) = self.entities.identity(slot);
            let at = section(pos);
            while let Some((_, _, conn)) = players.next_if(|&(key, _, _)| key <= at) {
                self.blast_player(conn, blast, kind, attacker);
                pos = self.entities.identity(slot).2;
            }
            if blast.source.is_some_and(|source| id == source.entity_id)
                || blast.distance(pos) > 1.0
            {
                continue;
            }
            match slot.pool() {
                ITEMS if affect_items => {
                    let item = self.entities.item(slot);
                    if item.removed {
                        continue;
                    }
                    let impact =
                        blast.impact(&self.world, pos, ITEM_HEIGHT * 0.85, item.bbox(), 0.0);
                    if !wind {
                        self.hurt_item(slot, kind.registry_name(), impact.damage, false);
                    }
                    let item = self.entities.item_mut(slot);
                    push(&mut item.vel, impact.impulse);
                    item.sync.urgent = true;
                }
                ITEMS => {}
                ORBS => {
                    let orb = self.entities.orb(slot);
                    if orb.count <= 0 {
                        continue;
                    }
                    let [x, y, z] = pos;
                    let bounds = Aabb {
                        min: [x - 0.25, y, z - 0.25],
                        max: [x + 0.25, y + 0.5, z + 0.25],
                    };
                    let impact = blast.impact(&self.world, pos, 0.5 * 0.85_f32 as f64, bounds, 0.0);
                    let orb = self.entities.orb_mut(slot);
                    if !wind && orb.saved.hurt(impact.damage, false) == Some(true) {
                        orb.count = 0;
                    }
                    push(&mut orb.velocity, impact.impulse);
                }
                _ if !wind && self.entities.is_guided(slot) && !self.entities.removed(slot) => {
                    self.break_guided(slot, true);
                }
                _ if slot.is_fixture() && !wind && affect_items => {
                    let blow = self.blow_by(cause, Force::Shove);
                    self.knock(slot, blow);
                }
                crate::entity::CRYSTALS if !wind => {
                    if self.entities.crystal_mut(slot).destroy(false) {
                        self.release_root(slot);
                        self.crystal_lost(slot, cause);
                    }
                }
                crate::entity::BOATS | crate::entity::CARTS
                    if matches!(blast.interaction, Interaction::Wind | Interaction::Gust) =>
                {
                    // A player steers their boat locally. Carts still take the impulse.
                    if slot.pool() == crate::entity::BOATS
                        && self.entities.links.riders(id).next().is_some_and(|driver| {
                            self.players.iter().any(|p| p.entity_id == driver)
                        })
                    {
                        continue;
                    }
                    if let Some(bounds) = self.entities.bounds(slot) {
                        let impact = blast.impact(
                            &self.world,
                            pos,
                            self.entities.eye_height(slot),
                            bounds,
                            0.,
                        );
                        push(self.entities.velocity_mut(slot).unwrap(), impact.impulse);
                    }
                }
                crate::entity::BOATS if !self.entities.removed(slot) => {
                    let bounds = self.entities.boat(slot).bounds();
                    let impact = blast.impact(&self.world, pos, 0.28125, bounds, 0.);
                    if !wind {
                        self.hurt_boat(slot, impact.damage, super::boats::VehicleHit::Normal);
                    }
                    push(&mut self.entities.boat_mut(slot).velocity, impact.impulse);
                }
                crate::entity::CARTS if !self.entities.removed(slot) => {
                    let bounds = self.entities.cart(slot).bounds();
                    let impact = blast.impact(&self.world, pos, 0.35, bounds, 0.);
                    if !wind {
                        self.hurt_cart(slot, impact.damage, super::boats::VehicleHit::Normal, true);
                    }
                    push(&mut self.entities.cart_mut(slot).velocity, impact.impulse);
                }
                crate::entity::STANDS if !self.entities.removed(slot) => {
                    let stand = self.entities.stand(slot);
                    let resistance = stand.attribute(EXPLOSION_RESISTANCE, 0.0)
                        + stand
                            .gear()
                            .map(|(slot, stack)| {
                                crate::enchantments::attribute_value(
                                    stack,
                                    1 << slot,
                                    EXPLOSION_RESISTANCE,
                                    0.0,
                                )
                            })
                            .sum::<f64>();
                    let eye = stand.eye()[1] - pos[1];
                    let impact = blast.impact(&self.world, pos, eye, stand.bounds(), resistance);
                    if !wind {
                        self.damage_stand(slot, impact.damage, kind, Default::default());
                    }
                    self.entities.stand_mut(slot).push(impact.impulse);
                }
                crate::entity::PROPS if self.entities.is_knot(slot) => {
                    if !wind && affect_items {
                        self.break_knot(id);
                    }
                }
                crate::entity::PROPS if !self.entities.removed(slot) => {
                    let prop = self.entities.prop(slot);
                    let eye = self.entities.eye_height(slot);
                    let impact = blast.impact(&self.world, pos, eye, prop.bounds(), 0.0);
                    let mut velocity = prop.velocity();
                    push(&mut velocity, impact.impulse);
                    self.entities.prop_mut(slot).set_velocity(velocity);
                }
                TNT => {
                    let entity = self.entities.tnt(slot);
                    if entity.removed {
                        continue;
                    }
                    // Vanilla pushes primed TNT from its feet, not its eyes.
                    let impact = blast.impact(&self.world, pos, 0.0, entity.bounds(), 0.0);
                    push(&mut self.entities.tnt_mut(slot).velocity, impact.impulse);
                }
                _ if slot.is_mob() => {
                    let mob = self.entities.mob(slot);
                    if mob.death_ticks >= 20 {
                        continue;
                    }
                    let resistance = mob.enchanted_attribute(EXPLOSION_RESISTANCE, 0.);
                    let impact = blast.impact(
                        &self.world,
                        pos,
                        mob.dimensions()[2],
                        mob.bbox(),
                        resistance,
                    );
                    if !wind {
                        self.damage_mob(
                            slot,
                            impact.damage,
                            kind.registry_name(),
                            attacker,
                            0,
                            false,
                        );
                    }
                    let mob = self.entities.mob_mut(slot);
                    push(&mut mob.vel, impact.impulse);
                    mob.sync.mark_urgent();
                }
                _ => {}
            }
        }
        for (_, _, conn) in players {
            self.blast_player(conn, blast, kind, attacker);
        }
        if !wind {
            self.blast_parts(blast, &area, kind, attacker);
        }
    }

    fn blast_player(
        &mut self,
        conn: super::ConnId,
        blast: &Explosion,
        kind: DamageKind,
        attacker: Option<(i32, [f64; 3])>,
    ) {
        let Some(index) = self.players.iter().position(|p| p.conn == conn) else {
            return;
        };
        let player = &self.players[index];
        if player.vitals.is_dead()
            || player.game_mode == GameMode::Spectator
            || blast.distance(player.position) > 1.0
        {
            return;
        }
        let wind = blast.is_wind();
        let resistance = player.tuned(EXPLOSION_RESISTANCE, || {
            let worn = crate::inventory::ARMOUR.map(|slot| {
                crate::enchantments::attribute_value(
                    player.inventory.slot(slot),
                    crate::enchantments::armour_mask(slot),
                    EXPLOSION_RESISTANCE,
                    0.0,
                )
            });
            worn.into_iter().sum()
        });
        let eye_height = player.actor().eye_position()[1] - player.position[1];
        let impact = blast.impact(
            &self.world,
            player.position,
            eye_height,
            player.hitbox(),
            resistance,
        );
        let can_be_pushed = player.game_mode != GameMode::Creative || !player.flying;
        let hurt = if wind {
            if matches!(blast.interaction, Interaction::Wind)
                && can_be_pushed
                && impact.impulse != [0.0; 3]
            {
                self.players[index].wind_origin =
                    Some(super::survival::WindOrigin::Charge(player.position[1]));
                self.players[index].wind_grace = 40;
            }
            false
        } else {
            let [x, _, z] = player.position;
            self.hurt_with_source(
                index,
                kind,
                impact.damage,
                HitSource {
                    cause: attacker,
                    direct: blast.source.map(|s| s.entity_id),
                    direction: Some([x - blast.centre[0], z - blast.centre[2]]),
                    ..HitSource::default()
                },
            )
        };
        if can_be_pushed && let Some(player) = self.players.iter_mut().find(|p| p.conn == conn) {
            player.add_motion(impact.impulse);
            if hurt {
                player.mark_hit_motion();
            }
        }
    }

    /// A body made of parts is hit once more for each of them, though only
    /// the whole of it is pushed.
    fn blast_parts(
        &mut self,
        blast: &Explosion,
        area: &Aabb,
        kind: DamageKind,
        attacker: Option<(i32, [f64; 3])>,
    ) {
        let source = blast.source.map(|source| source.entity_id);
        let mut hits = SmallVec::<[_; 8]>::new();
        self.entities.visit_parts(area, |slot, part, bounds| {
            let near = blast.distance(super::projectiles::foot(&bounds)) <= 1.;
            if near && Some(self.entities.mob(slot).id) != source {
                hits.push((slot, part, bounds));
            }
        });
        for (slot, part, bounds) in hits {
            let eye = (bounds.max[1] - bounds.min[1]) * 0.85;
            let foot = super::projectiles::foot(&bounds);
            let impact = blast.impact(&self.world, foot, eye, bounds, 0.);
            let source = HitSource {
                part,
                ..HitSource::melee(attacker)
            };
            self.damage_mob_from(slot, impact.damage, kind.registry_name(), source, 0, false);
        }
    }

    fn blast_block(
        &mut self,
        pos: BlockPos,
        radius: Option<f32>,
        drops_enabled: bool,
        source: Option<Source>,
        drops: &mut Vec<(BlockPos, ItemStack)>,
        effects: &mut Vec<Effect>,
    ) {
        let state = self.world.block(pos);
        if state.data().is_air() {
            return;
        }
        if state.block() == block::TNT.block() {
            // TNT caught in a blast goes off itself instead of dropping.
            self.blast_write(pos, block::AIR, effects);
            self.chain_tnt(pos, source.and_then(|s| s.cause_id));
            return;
        }
        let entity = self.world.remove_block_entity(pos);
        if state.block() == block::CREAKING_HEART.block() {
            let player = source
                .and_then(|s| s.cause_id)
                .and_then(|id| self.players.iter().position(|p| p.entity_id == id));
            self.break_heart(
                player,
                pos,
                state,
                entity.as_ref(),
                source.map(|s| s.entity_id),
            );
        }
        if drops_enabled {
            let empty = &ItemStack::EMPTY;
            let shulker = match &entity {
                Some(BlockEntityData::Storage(storage))
                    if storage.kind == StorageKind::ShulkerBox && !loot::block_replaced(state) =>
                {
                    Some(storage)
                }
                _ => None,
            };
            let time = self.world.game_time();
            let saved = entity
                .as_ref()
                .filter(|_| glowberry_data::definitions::any())
                .map(|data| data.save_nbt(pos, time));
            if let Some(id) = state.block().loot_owner() {
                loot::block_sequence(&mut self.world, id, |world, rng| {
                    let context = Breaking {
                        state,
                        pos,
                        tool: empty,
                        metadata: entity.as_ref().and_then(BlockEntityData::metadata),
                        breaker: source.is_some(),
                        luck: 0.0,
                        explosion_radius: radius,
                        block_at: &|at| world.block(at),
                        stage: Stage::block(world, saved.as_ref()).map(|(world, mut stage)| {
                            stage.cast = Cast::around(&self.players, &self.entities);
                            stage.cast.this = source.and_then(|s| stage.cast.find(s.entity_id));
                            (world, stage)
                        }),
                    };
                    loot::for_block_drop(&context, rng, |stack| {
                        if stack.is_empty() {
                            return;
                        }
                        let stack = match shulker {
                            Some(storage) => storage.pack_shulker(stack),
                            None => stack,
                        };
                        combine_drop(drops, pos, stack)
                    });
                });
            }
        }
        // Loose contents survive even when the block itself drops nothing.
        // A shulker's slots travel only on the box. Blasts award no furnace XP.
        match entity {
            Some(BlockEntityData::Storage(storage)) if storage.kind == StorageKind::ShulkerBox => {}
            Some(BlockEntityData::Furnace(furnace)) => {
                for stack in furnace.items {
                    self.spawn_block_drop(pos, stack);
                }
            }
            Some(data) => self.drop_removed_block_entity(pos, state, data),
            None => {}
        }
        self.blast_write(pos, block::AIR, effects);
        self.release_silverfish(pos, state);
    }

    fn light_blast_fires(&mut self, positions: &[BlockPos], effects: &mut Vec<Effect>) {
        let fire = BlockId::from_name("minecraft:fire")
            .unwrap()
            .default_state();
        let soul_fire = BlockId::from_name("minecraft:soul_fire")
            .unwrap()
            .default_state();
        for &pos in positions {
            if self.rng.below(3) != 0 || !self.world.block(pos).data().is_air() {
                continue;
            }
            let below = self.world.block(BlockPos::new(pos.x, pos.y - 1, pos.z));
            let data = below.data();
            if data.has_occlusion() && crate::block::is_full_block(data.occlusion.boxes()) {
                let state = if tags::block::SOUL_FIRE_BASE_BLOCKS.contains(below.block().0) {
                    soul_fire
                } else {
                    fire
                };
                self.blast_write(pos, state, effects);
            }
        }
    }

    fn blast_write(
        &mut self,
        pos: BlockPos,
        state: glowberry_data::BlockState,
        effects: &mut Vec<Effect>,
    ) {
        let mut level = blocks!(self);
        level.effects = std::mem::take(effects);
        level.set_block(pos, state, flags::DEFAULT);
        *effects = level.effects;
        self.apply_effects(effects.drain(..));
    }

    fn send_explosion(&self, blast: &Explosion, block_count: i32, destroys_blocks: bool) {
        let particles = StaticRegistry::get("minecraft:particle_type").unwrap();
        let particle = |name| particles.id_of(name).unwrap() as i32;
        let wind = blast.is_wind();
        let particle_id = particle(if wind && blast.power >= 2.0 {
            "minecraft:gust_emitter_large"
        } else if wind {
            "minecraft:gust_emitter_small"
        } else if blast.power >= 2.0 && destroys_blocks {
            "minecraft:explosion_emitter"
        } else {
            "minecraft:explosion"
        });
        let packet = Explode {
            position: blast.centre,
            power: blast.power,
            block_count,
            particle_id: Some(particle_id),
            sound: blast.source.is_none_or(|source| !source.silent).then(|| {
                SoundEventId::from_name(
                    if matches!(blast.interaction, Interaction::Gust | Interaction::Charged) {
                        "minecraft:entity.breeze.wind_burst"
                    } else if wind {
                        "minecraft:entity.wind_charge.wind_burst"
                    } else {
                        "minecraft:entity.generic.explode"
                    },
                )
                .unwrap()
            }),
            block_particles: if wind {
                &[]
            } else {
                &[
                    (particle("minecraft:poof"), 0.5),
                    (particle("minecraft:smoke"), 1.0),
                ]
            },
        };
        let mut shared = None;
        for player in &self.players {
            if distance_squared(player.position, blast.centre) < 64.0 * 64.0 {
                player.send_bytes(shared.get_or_insert_with(|| encode(&packet)).clone());
            }
        }
    }
}

fn combine_drop(drops: &mut Vec<(BlockPos, ItemStack)>, pos: BlockPos, mut stack: ItemStack) {
    for (_, existing) in drops.iter_mut() {
        let room = (16 - existing.count()).min(stack.count());
        if room > 0 && stacks_merge(existing, &stack) {
            *existing = existing.with_count(existing.count() + room);
            stack = stack.with_count(stack.count() - room);
            if stack.is_empty() {
                return;
            }
        }
    }
    drops.push((pos, stack));
}

/// One bit per block in a 16-cube around the blast. A zero mask bypasses the cache.
fn blast_bit(origin: BlockPos, pos: BlockPos) -> (usize, u16) {
    let x = pos.x - origin.x + 8;
    let y = pos.y - origin.y + 8;
    let z = pos.z - origin.z + 8;
    if (x | y | z) as u32 >= 16 {
        return (0, 0);
    }
    ((y * 16 + z) as usize, 1 << x)
}

/// Rays originate at the centre and fan out through the surface of a 16-cube.
fn trace(
    world: &BlockView<'_>,
    centre: [f64; 3],
    power: f32,
    interaction: Interaction,
    mut random: impl FnMut() -> f32,
    reached: &mut HashSet<BlockPos>,
) {
    const EDGE: i32 = 15;
    const STEP: f64 = 0.3_f32 as f64;
    const LOSS: f32 = 0.22500001;
    let origin = block_at(centre);
    let mut transparent = [0_u16; 16 * 16];
    for x in 0..=EDGE {
        for y in 0..=EDGE {
            for z in 0..=EDGE {
                if [x, y, z].into_iter().all(|lane| lane != 0 && lane != EDGE) {
                    continue;
                }
                let vector = [x, y, z].map(|lane| f64::from(lane as f32 / EDGE as f32 * 2.0 - 1.0));
                let length = distance_squared(vector, [0.0; 3]).sqrt();
                let step = vector.map(|axis| axis / length * STEP);
                let mut energy = power * (0.7 + random() * 0.6);
                let mut point = centre;
                let mut previous = None;
                let mut resistance = 0.0;
                while energy > 0.0 {
                    let pos = block_at(point);
                    let mut record = false;
                    if previous != Some(pos) {
                        if !(MIN_Y..MIN_Y + HEIGHT).contains(&pos.y)
                            || !(-30_000_000..30_000_000).contains(&pos.x)
                            || !(-30_000_000..30_000_000).contains(&pos.z)
                        {
                            break;
                        }
                        previous = Some(pos);
                        let (row, bit) = blast_bit(origin, pos);
                        // A duplicate insert can grow a full set and change its drain order.
                        if transparent[row] & bit != 0 && reached.len() < reached.capacity() {
                            resistance = 0.0;
                        } else {
                            let state = world.block(pos);
                            let protected =
                                matches!(interaction, Interaction::PrimedCart)
                                    && (crate::block::rails::is_rail(state)
                                        || crate::block::rails::is_rail(
                                            world.block(BlockPos::new(pos.x, pos.y + 1, pos.z)),
                                        ));
                            resistance = if protected {
                                0.
                            } else if matches!(
                                interaction,
                                Interaction::Wind
                                    | Interaction::Gust
                                    | Interaction::Charged
                                    | Interaction::WindBurst(_)
                            ) {
                                if tags::block::BLOCKS_WIND_CHARGE_EXPLOSIONS
                                    .contains(state.block().0)
                                {
                                    break;
                                }
                                0.0
                            } else {
                                let loss = resistance_loss(state);
                                if matches!(interaction, Interaction::BlueSkull)
                                    && !tags::block::WITHER_IMMUNE.contains(state.block().0)
                                {
                                    // Blue skulls cap resistance at 0.8 before converting it to ray loss.
                                    loss.min((0.8 + 0.3) * 0.3)
                                } else {
                                    loss
                                }
                            };
                            record = !protected;
                            // Energy is positive on entry, so a lossless block is always reached.
                            if record && resistance == 0.0 {
                                transparent[row] |= bit;
                            }
                        }
                    }
                    energy -= resistance;
                    if record && energy > 0.0 {
                        reached.insert(pos);
                    }
                    push(&mut point, step);
                    energy -= LOSS;
                }
            }
        }
    }
}

fn resistance_loss(state: glowberry_data::BlockState) -> f32 {
    let fluid = !state.data().fluid.is_empty();
    if state.data().is_air() && !fluid {
        return 0.0;
    }
    let block = state.block().data().explosion_resistance;
    // Both water and lava have blast resistance 100, even inside another block.
    (if fluid { block.max(100.0) } else { block } + 0.3) * 0.3
}

struct Impact {
    damage: f32,
    impulse: [f64; 3],
}

impl Explosion {
    pub(super) fn trace_blocks(
        &self,
        world: &BlockView<'_>,
        random: impl FnMut() -> f32,
        reached: &mut HashSet<BlockPos>,
    ) {
        // Water flowing into an anchor stops every ray at its origin.
        // The blast still strikes entities and sends its packet.
        if !matches!(self.interaction, Interaction::RespawnBlock { water: true }) {
            trace(
                world,
                self.centre,
                self.power,
                self.interaction,
                random,
                reached,
            );
        }
    }

    fn distance(&self, pos: [f64; 3]) -> f64 {
        distance_squared(pos, self.centre).sqrt() / f64::from(self.power * 2.0)
    }

    // The projectile that set off the cart is still in flight during the blast.
    pub(super) fn push_projectile(
        &self,
        world: &BlockView<'_>,
        arrow: &mut crate::entity::arrow::Arrow,
    ) {
        if self.power >= 1.0e-5 && self.distance(arrow.pos) <= 1.0 {
            let impact = self.impact(world, arrow.pos, 0.13, arrow.hitbox(), 0.);
            push(&mut arrow.velocity, impact.impulse);
        }
    }

    fn impact(
        &self,
        world: &BlockView<'_>,
        pos: [f64; 3],
        eye_height: f64,
        bounds: Aabb,
        resistance: f64,
    ) -> Impact {
        let impact = (1.0 - self.distance(pos)) * f64::from(exposure(world, bounds, self.centre));
        let strength = match self.interaction {
            Interaction::Wind => f64::from(1.22_f32),
            Interaction::WindBurst(multiplier) => f64::from(multiplier),
            _ => 1.0,
        };
        let eye = [pos[0], pos[1] + eye_height, pos[2]];
        let direction = std::array::from_fn(|axis| eye[axis] - self.centre[axis]);
        let length = distance_squared(direction, [0.0; 3]).sqrt();
        let impulse = if length < 1.0e-5 {
            [0.0; 3]
        } else {
            direction.map(|component| {
                component / length * impact * (1.0 - resistance.clamp(0.0, 1.0)) * strength
            })
        };
        Impact {
            damage: ((impact * impact + impact) * 0.5 * 7.0 * f64::from(self.power * 2.0) + 1.0)
                as f32,
            impulse,
        }
    }
}

fn exposure(world: &BlockView<'_>, bounds: Aabb, centre: [f64; 3]) -> f32 {
    let size: [f64; 3] = std::array::from_fn(|i| bounds.max[i] - bounds.min[i]);
    let step = size.map(|width| (2.0 * width + 1.0).recip());
    let [x_offset, _, z_offset] = step.map(|stride| (1.0 - (1.0 / stride).floor() * stride) * 0.5);
    let samples = |stride| {
        std::iter::successors(Some(0.0), move |&value| Some(value + stride))
            .take_while(|&value| value <= 1.0)
    };
    let (mut visible, mut total) = (0, 0);
    for x in samples(step[0]) {
        for y in samples(step[1]) {
            for z in samples(step[2]) {
                let point = [
                    bounds.min[0] + x * size[0] + x_offset,
                    bounds.min[1] + y * size[1],
                    bounds.min[2] + z * size[2] + z_offset,
                ];
                visible += u32::from(
                    point == centre || !Ray::between(point, centre).hits_collision(world),
                );
                total += 1;
            }
        }
    }
    visible as f32 / total as f32
}

fn push(velocity: &mut [f64; 3], impulse: [f64; 3]) {
    for (component, delta) in velocity.iter_mut().zip(impulse) {
        *component += delta;
    }
}

fn distance_squared(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}

#[cfg(test)]
mod tests {
    use crate::block::Blocks;
    use glowberry_data::{BlockState, property::WATERLOGGED};
    use glowberry_features::random::CarverRandom;

    use super::*;

    struct TerrainFixture<'a>(&'a dyn Fn(BlockPos) -> BlockState);

    impl Blocks<crate::world::World> for TerrainFixture<'_> {
        fn block(&self, pos: BlockPos) -> BlockState {
            self.0(pos)
        }

        fn set_block(&mut self, _: BlockPos, _: BlockState) -> Option<BlockState> {
            unreachable!("the fixture only supplies terrain to the blast rays")
        }
    }

    #[test]
    fn respawn_blasts_match_vanilla() {
        let Some(path) = std::env::var_os("GLOWBERRY_BLAST_TRACE") else {
            return;
        };
        let trace = std::fs::read_to_string(path).unwrap();
        let site = BlockPos::new(8, 160, 8);
        for line in trace.lines() {
            let fields: Vec<_> = line.split_whitespace().collect();
            let state = match fields[1] {
                "block.minecraft.red_bed" => block::RED_BED,
                "block.minecraft.straw_bed" => block::STRAW_BED,
                "block.minecraft.respawn_anchor" => block::RESPAWN_ANCHOR,
                other => panic!("unexpected block {other}"),
            };
            let (level, column) = fields[2].split_once(',').unwrap();
            let water = match level {
                "-1" => block::AIR,
                level => block::WATER
                    .with(glowberry_data::property::LEVEL, level.parse().unwrap())
                    .unwrap(),
            };
            let world = &TerrainFixture(&|pos| match (pos.x, pos.y, pos.z) {
                (9, 160, 8) => water,
                (9, 159, 8) if column == "true" => block::WATER,
                (_, 159, _) => block::DIRT,
                _ => block::AIR,
            });
            let Some(blast) = Explosion::respawn_block(world, site, state) else {
                assert_eq!(fields[4], "none");
                continue;
            };
            let [x, dy, z] = [4, 5, 6].map(|i| fields[i].parse::<f64>().unwrap());
            assert_eq!(blast.centre, [x, 160.0 + dy, z]);
            assert_eq!(blast.power, fields[7].parse::<f32>().unwrap());
            let mut reached = HashSet::new();
            let mut rng = CarverRandom::new(42);
            blast.trace_blocks(world, || rng.next_f32(), &mut reached);
            assert_eq!(reached.len(), fields[8].parse::<usize>().unwrap(), "{line}");
            let mut crater: Vec<_> = reached
                .iter()
                .filter(|pos| pos.y == 159)
                .map(|pos| (pos.z, pos.x))
                .collect();
            crater.sort_unstable();
            assert_eq!(
                crater
                    .iter()
                    .map(|(z, x)| format!("{x},{z}"))
                    .collect::<Vec<_>>(),
                fields[9..]
            );
        }
    }

    #[test]
    fn seeded_craters_match_the_vanilla_probe() {
        let ground = TerrainFixture(&|pos| if pos.y == 79 { block::DIRT } else { block::AIR });
        let stone = TerrainFixture(&|pos| {
            if (73..=87).contains(&pos.y) {
                block::STONE
            } else {
                block::AIR
            }
        });
        let mut reached = HashSet::new();
        for (terrain, power, count, destroyed_count, expected) in [
            (&ground, 3.0, 383, 25, 0x169e_ffa1_f668_522c),
            (&ground, 6.0, 2290, 73, 0x4f9b_ed00_5d41_a80d),
            (&stone, 3.0, 1, 1, 0x1e98_f218_934f_32a7),
            (&stone, 6.0, 10, 10, 0x5604_349f_4f20_09f6),
        ] {
            let mut rng = CarverRandom::new(42);
            trace(
                terrain,
                [8.5, 80.0, 8.5],
                power,
                Interaction::Tnt,
                || rng.next_f32(),
                &mut reached,
            );
            assert_eq!(reached.len(), count);
            let mut destroyed: Vec<_> = reached
                .drain()
                .filter(|&pos| !terrain.block(pos).data().is_air())
                .map(|pos| [pos.x, pos.y - 80, pos.z])
                .collect();
            destroyed.sort_unstable();
            assert_eq!(destroyed.len(), destroyed_count);
            let hash = destroyed
                .into_iter()
                .flatten()
                .fold(0xcbf2_9ce4_8422_2325_u64, |hash, coord| {
                    (hash ^ u64::from(coord as u32)).wrapping_mul(0x100_0000_01b3)
                });
            assert_eq!(hash, expected);
        }
    }

    #[test]
    fn charged_matches_vanilla() {
        let Ok(path) = std::env::var("GLOWBERRY_CHARGED_TRACE") else {
            return;
        };
        let world = TerrainFixture(&|_| block::AIR);
        let mut samples = 0;
        for line in std::fs::read_to_string(path).unwrap().lines() {
            let row = line.split_whitespace().collect::<Vec<_>>();
            assert_eq!(row[2], "20");
            if row[1] == "-1" {
                assert_eq!(row[3], "0");
                continue;
            }
            assert_eq!(row[3], "1");
            let blast = Explosion {
                centre: [8.5, row[4].parse().unwrap(), 8.5],
                power: row[5].parse().unwrap(),
                fire: false,
                interaction: Interaction::Charged,
                source: None,
            };
            let bounds = Aabb {
                min: [10.2, 100., 8.2],
                max: [10.8, 101.8, 8.8],
            };
            let hit = blast.impact(&world, [10.5, 100., 8.5], f64::from(1.62_f32), bounds, 0.);
            for (value, component) in hit.impulse.into_iter().zip(&row[6..9]) {
                let expected: f64 = component.trim_matches(['(', ')', ',']).parse().unwrap();
                assert!((value - expected).abs() < 1e-6, "{line}: {value}");
            }
            samples += 1;
        }
        assert_eq!(samples, 8);
    }

    #[test]
    fn distance_and_cover_match_damage_and_impulse_in_vanilla() {
        let world = TerrainFixture(&|pos| {
            if pos.x == 10 && (207..=210).contains(&pos.y) && (7..=9).contains(&pos.z) {
                block::STONE
            } else {
                block::AIR
            }
        });
        let blast = Explosion {
            centre: [8.5, 208.0, 8.5],
            power: 3.0,
            fire: false,
            interaction: Interaction::Keep,
            source: None,
        };
        let half_width = (0.9_f32 / 2.0) as f64;
        let height = 0.9_f32 as f64;
        let eye = 0.765_f32 as f64;
        for (pos, damage, impulse) in [
            ([5.5, 208.0, 8.5], 16.75, [-0.484495897, 0.123546451, 0.0]),
            (
                [8.5, 208.0, 3.5],
                5.083336,
                [0.0, 0.025206675, -0.164749511],
            ),
            ([11.5, 208.0, 8.5], 1.0, [0.0; 3]),
        ] {
            let [x, y, z] = pos;
            let bounds = Aabb {
                min: [x - half_width, y, z - half_width],
                max: [x + half_width, y + height, z + half_width],
            };
            let actual = blast.impact(&world, pos, eye, bounds, 0.0);
            assert!((actual.damage - damage).abs() < 0.000_01);
            for (actual, expected) in actual.impulse.into_iter().zip(impulse) {
                assert!((actual - expected).abs() < 0.000_001);
            }
        }
    }

    #[test]
    fn cached_cart_rays_preserve_drain_order() {
        let centre = [-24.5, -20.0, -32.5];
        let rail = block_at(centre);
        let support = rail.offset([0, -1, 0]);
        let world = TerrainFixture(&|pos| match pos {
            p if p == rail => block::RAIL,
            p if p == support => block::STONE,
            _ => block::AIR,
        });
        let mut cached = HashSet::new();
        // Clone the empty set so both traces have the same random hash keys.
        let mut uncached = cached.clone();
        let mut rng = CarverRandom::new(42);
        trace(
            &world,
            centre,
            10.0,
            Interaction::PrimedCart,
            || rng.next_f32(),
            &mut cached,
        );

        // A primed cart passes through the rail and its support without
        // reaching either. Everywhere else is air. Insert every ray's hits,
        // including duplicates, as the set supplies the order for shuffling.
        let mut reference = CarverRandom::new(42);
        for x in 0..16 {
            for y in 0..16 {
                for z in 0..16 {
                    if [x, y, z].into_iter().all(|v| (1..15).contains(&v)) {
                        continue;
                    }
                    let ray = [x, y, z].map(|v| f64::from(v as f32 / 15.0 * 2.0 - 1.0));
                    let length = distance_squared(ray, [0.0; 3]).sqrt();
                    let step = ray.map(|v| v / length * f64::from(0.3_f32));
                    let mut energy = 10.0 * (0.7 + reference.next_f32() * 0.6);
                    let mut point = centre;
                    let mut previous = None;
                    while energy > 0.0 {
                        let pos = block_at(point);
                        if previous != Some(pos) && pos != rail && pos != support {
                            uncached.insert(pos);
                        }
                        previous = Some(pos);
                        push(&mut point, step);
                        energy -= 0.22500001;
                    }
                }
            }
        }
        assert_eq!(rng.next_f32(), reference.next_f32());
        assert!(uncached.iter().any(|p| p.y < rail.y - 8));
        assert!(uncached.iter().any(|p| p.y > rail.y + 7));
        assert_eq!(cached.len(), uncached.len());
        for (index, (hit, expected)) in cached.drain().zip(uncached.drain()).enumerate() {
            assert_eq!(hit, expected, "drain position {index}");
        }
    }

    #[test]
    fn waterlogged_slab_shields_the_block_while_a_dry_slab_breaks() {
        let world = TerrainFixture(&|pos| {
            let slab = BlockId::from_name("minecraft:oak_slab")
                .unwrap()
                .default_state();
            match (pos.x, pos.y, pos.z) {
                (8, 240, 8) => slab.with(WATERLOGGED, true).unwrap(),
                (9, 240, 8) => slab,
                _ => block::AIR,
            }
        });
        let mut rng = CarverRandom::new(42);
        let mut reached = HashSet::new();
        trace(
            &world,
            [9.5, 240.6, 8.5],
            6.0,
            Interaction::Tnt,
            || rng.next_f32(),
            &mut reached,
        );
        assert!(!reached.contains(&BlockPos::new(8, 240, 8)));
        assert!(reached.contains(&BlockPos::new(9, 240, 8)));
    }

    #[test]
    fn saved_display_contents_drop_once_on_blast_or_replacement() {
        use crate::game::entity_chunks::tests::{TestWorld, load, open_game};
        use crate::world::chunk::ChunkPos;
        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-display-{}", uuid::Uuid::new_v4())),
        );
        let mut game = open_game(&dir.0);
        load(&mut game, ChunkPos { x: 0, z: 0 });
        let pos = BlockPos::new(8, 80, 8);
        for (state, slot, name, count) in [
            (block::OAK_SHELF, 2, "diamond", 17),
            (block::CHISELED_BOOKSHELF, 5, "book", 1),
            (block::JUKEBOX, 0, "music_disc_cat", 1),
        ] {
            let item = glowberry_data::ItemId::from_name(name).unwrap();
            for blast in [false, true] {
                game.world.set_block(pos, state);
                assert!(crate::block::display::write(
                    &mut game.world,
                    pos,
                    slot,
                    ItemStack::new(item, count, None)
                ));
                let saved = game
                    .world
                    .block_entity(pos)
                    .unwrap()
                    .data
                    .save_nbt(pos, game.world.game_time());
                game.world
                    .set_block_entity(pos, BlockEntityData::from_nbt(Box::new(saved)));
                if blast {
                    game.blast_block(pos, None, true, None, &mut Vec::new(), &mut Vec::new());
                    let dropped = (0..game.entities.len())
                        .map(|i| &game.entities.item(game.entities.at(i)).stack)
                        .filter(|stack| stack.item() == item)
                        .map(ItemStack::count)
                        .sum::<i32>();
                    assert_eq!(dropped, count);
                } else {
                    let mut dropped = 0;
                    game.world
                        .set_block_with_drops(pos, block::AIR, false, |stack| {
                            assert_eq!(stack.item(), item);
                            dropped += stack.count();
                        });
                    assert_eq!(dropped, count);
                }
                assert!(game.world.block_entity(pos).is_none());
            }
        }
        game.world.shutdown();
    }

    #[test]
    fn mob_griefing_protects_container_contents_until_the_block_breaks() {
        use glowberry_anvil::gamerules::{RuleValue, find_rule};
        use glowberry_data::ItemId;

        use crate::block_entity::{StorageBlockEntity, StorageKind};
        use crate::game::entity_chunks::tests::{TestWorld, load, open_game};
        use crate::world::chunk::ChunkPos;

        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-blast-test-{}", uuid::Uuid::new_v4())),
        );
        let mut game = open_game(&dir.0);
        load(&mut game, ChunkPos { x: 0, z: 0 });
        let pos = BlockPos::new(8, 80, 8);
        let chest = BlockId::from_name("minecraft:chest")
            .unwrap()
            .default_state();
        game.world.set_block(pos, chest);
        let mut storage = StorageBlockEntity::new(StorageKind::Chest);
        let item = ItemId::from_name("minecraft:diamond").unwrap();
        storage.items[0] = ItemStack::new(item, 37, None);
        game.world
            .set_block_entity(pos, BlockEntityData::Storage(storage));
        let rule = find_rule("mob_griefing").unwrap();
        let blast = || Explosion {
            centre: [8.5, 80.5, 8.5],
            power: 3.0,
            fire: false,
            interaction: Interaction::Mob,
            source: None,
        };
        assert!(game.world.set_game_rule(rule, RuleValue::Bool(false)));
        game.explode(blast());
        assert_eq!(game.world.block(pos), chest);
        assert_eq!(game.entities.len(), 0);

        assert!(game.world.set_game_rule(rule, RuleValue::Bool(true)));
        game.explode(blast());
        assert_eq!(game.world.block(pos), block::AIR);
        assert!(game.world.block_entity(pos).is_none());
        let diamonds = (0..game.entities.len())
            .map(|index| &game.entities.item(game.entities.at(index)).stack)
            .filter(|stack| stack.item() == item)
            .map(ItemStack::count)
            .sum::<i32>();
        assert_eq!(diamonds, 37);

        game.world.set_block(pos, chest);
        let mut named = StorageBlockEntity::new(StorageKind::Chest);
        named.extra = Some(Box::new(
            glowberry_nbt::Compound::new().with("CustomName", "Box"),
        ));
        game.world
            .set_block_entity(pos, BlockEntityData::Storage(named));
        let mut drops = Vec::new();
        game.blast_block(pos, None, true, None, &mut drops, &mut Vec::new());
        let nbt = drops[0].1.to_nbt(|_| {}).unwrap();
        assert_eq!(
            nbt.compound("components")
                .unwrap()
                .str("minecraft:custom_name"),
            Some("Box")
        );
        game.world.shutdown();
    }

    #[test]
    #[ignore = "release-mode blast timing"]
    fn explosion_benchmark() {
        use std::time::Instant;

        use crate::game::entity_chunks::tests::{TestWorld, load, open_game};
        use crate::world::chunk::ChunkPos;

        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-blast-bench-{}", uuid::Uuid::new_v4())),
        );
        let mut game = open_game(&dir.0);
        for x in -1..=1 {
            for z in -1..=1 {
                load(&mut game, ChunkPos { x, z });
            }
        }
        for (stone, y) in [(false, -60), (true, 112)] {
            let (low, high) = if stone {
                (y - 7, y + 7)
            } else {
                (y - 3, y - 1)
            };
            let material = |at| match (stone, at) {
                (true, _) => block::STONE,
                (false, -61) => block::GRASS_BLOCK,
                _ => block::DIRT,
            };
            let setup: Vec<_> = (-4..=20)
                .flat_map(|x| {
                    (low..=high).flat_map(move |y| (-4..=20).map(move |z| BlockPos::new(x, y, z)))
                })
                .collect();
            for &pos in &setup {
                game.world.set_block(pos, material(pos.y));
            }
            for power in [3.0, 6.0] {
                let mut samples = [0; 100];
                for i in 0..120 {
                    for &pos in &setup {
                        if game.world.block(pos) != material(pos.y) {
                            game.world.set_block(pos, material(pos.y));
                        }
                    }
                    game.world.tick();
                    let start = Instant::now();
                    game.explode(Explosion {
                        centre: [8.5, f64::from(y), 8.5],
                        power,
                        fire: false,
                        interaction: Interaction::Mob,
                        source: None,
                    });
                    let elapsed = start.elapsed().as_nanos();
                    if i >= 20 {
                        samples[i - 20] = elapsed;
                    }
                    game.changes.chunks.clear();
                    game.entities.remove_where(|_, _| true);
                }
                samples.sort_unstable();
                let scratch = &game.explosion;
                println!(
                    "{} power {power}: median {} ns, p99 {} ns, ray set capacity {}, positions capacity {}, loot capacity {}",
                    if stone { "stone" } else { "ground" },
                    samples[50],
                    samples[99],
                    scratch.reached.capacity(),
                    scratch.positions.capacity(),
                    scratch.drops.capacity()
                );
            }
        }
        game.world.shutdown();
    }

    #[test]
    fn creeper_drops_match_vanilla_probe() {
        let Ok(path) = std::env::var("GLOWBERRY_CREEPER_DROPS_TRACE") else {
            return;
        };
        use crate::{
            entity::projectile,
            game::{
                entity_chunks::tests::{TestWorld, load, open_game},
                projectiles::Shot,
            },
            world::chunk::ChunkPos,
        };
        use glowberry_anvil::{
            Difficulty,
            gamerules::{RuleValue, find_rule},
        };
        use glowberry_nbt::Compound;

        let trace = std::fs::read_to_string(path).unwrap();
        let discs = tags::item::CREEPER_DROP_MUSIC_DISCS;
        let mut checked = 0usize;

        for line in trace.lines() {
            let parts: Vec<_> = line.split_whitespace().collect();
            if parts.is_empty() {
                continue;
            }
            let kv = |key: &str| {
                parts
                    .iter()
                    .find_map(|p| p.strip_prefix(key).and_then(|rest| rest.strip_prefix('=')))
                    .unwrap_or_else(|| panic!("missing {key} in {line}"))
            };
            let dir = TestWorld(
                std::env::temp_dir().join(format!("glowberry-creeper-{}", uuid::Uuid::new_v4())),
            );
            let mut game = open_game(&dir.0);
            game.world.set_difficulty(Difficulty::Normal);
            game.world.set_day_time(18_000);
            load(&mut game, ChunkPos { x: 0, z: 0 });
            for x in 0..=15 {
                for z in 0..=15 {
                    game.world
                        .set_block(BlockPos::new(x, 79, z), block::BEDROCK);
                }
            }
            let mob_drops_rule = find_rule("mob_drops").unwrap();
            let grief_rule = find_rule("mob_griefing").unwrap();

            match parts[0] {
                "disc" => {
                    let mode = parts[1];
                    game.world.set_game_rule(
                        mob_drops_rule,
                        RuleValue::Bool(mode != "skeleton-mob-drops-off"),
                    );
                    let mut creeper_nbt =
                        Compound::new().with("NoAI", true).with("Health", 1.0_f32);
                    if mode == "charged-skeleton-arrow" {
                        creeper_nbt.insert("powered", true);
                    }
                    let creeper = game
                        .summon("minecraft:creeper", [8.5, 80.0, 8.5], creeper_nbt)
                        .unwrap();
                    let killer_kind = match mode {
                        "stray-arrow" => "minecraft:stray",
                        "bogged-arrow" => "minecraft:bogged",
                        "parched-arrow" => "minecraft:parched",
                        "wither-melee" => "minecraft:wither_skeleton",
                        "pillager-arrow" => "minecraft:pillager",
                        _ => "minecraft:skeleton",
                    };
                    let killer = game
                        .summon(
                            killer_kind,
                            [5.5, 80.0, 8.5],
                            Compound::new().with("NoAI", true),
                        )
                        .unwrap();
                    let (killer_id, killer_uuid, killer_pos) = {
                        let mob = game.entities.mob(killer);
                        (mob.id, mob.uuid.as_u128(), mob.pos)
                    };
                    if mode.ends_with("-melee") {
                        game.damage_mob(
                            creeper,
                            10.0,
                            "minecraft:mob_attack",
                            Some((killer_id, killer_pos)),
                            0,
                            false,
                        );
                    } else {
                        game.launch_projectile(
                            &projectile::ARROW,
                            Shot {
                                owner: (killer_id, killer_uuid),
                                position: [7.5, 80.5, 8.5],
                                direction: [1.0, 0.0, 0.0],
                                inherited: [0.0; 3],
                                speed: 2.0,
                                spread: 0.0,
                                base_damage: 5.0,
                                critical: false,
                                pickup: crate::entity::arrow::Pickup::Disallowed,
                                ammunition: crate::entity::arrow::plain_arrow(),
                                weapon: crate::loot::farm_stack("bow", 1),
                            },
                        );
                        if mode == "skeleton-dead-arrow" {
                            game.entities.remove_where(|_, s| s == killer);
                        }
                        for _ in 0..5 {
                            game.tick_entities();
                            if game.entities.mob(creeper).health <= 0.0 {
                                break;
                            }
                        }
                    }
                    assert!(game.entities.mob(creeper).health <= 0.0, "{line}");
                    let dropped: Vec<_> = game
                        .entities
                        .all_slots()
                        .filter(|s| s.pool() == ITEMS && !game.entities.item(*s).removed)
                        .map(|s| game.entities.item(s).stack.item())
                        .collect();
                    let disc_count = dropped.iter().filter(|id| discs.contains(id.0)).count();
                    let want_disc = line.contains("music_disc_");
                    assert_eq!(disc_count, usize::from(want_disc), "{line}");
                    if mode == "skeleton-mob-drops-off" {
                        assert!(dropped.is_empty(), "{line}");
                    }
                    checked += 1;
                }
                "head-single" => {
                    let victim_kind = format!("minecraft:{}", parts[1]);
                    game.summon(
                        &victim_kind,
                        [9.0, 80.0, 8.5],
                        Compound::new().with("NoAI", true).with("Health", 1.0_f32),
                    )
                    .unwrap();
                    game.summon(
                        "minecraft:creeper",
                        [8.5, 80.0, 8.5],
                        Compound::new()
                            .with("powered", true)
                            .with("ignited", true)
                            .with("Fuse", 1_i16),
                    )
                    .unwrap();
                    for _ in 0..3 {
                        game.tick_entities();
                        game.sweep_entities();
                    }
                    let dropped: Vec<_> = game
                        .entities
                        .all_slots()
                        .filter(|s| s.pool() == ITEMS && !game.entities.item(*s).removed)
                        .map(|s| {
                            game.entities
                                .item(s)
                                .stack
                                .item()
                                .name()
                                .strip_prefix("minecraft:")
                                .unwrap()
                        })
                        .collect();
                    let expected_head = [
                        "wither_skeleton_skull",
                        "zombie_head",
                        "skeleton_skull",
                        "creeper_head",
                        "piglin_head",
                    ]
                    .into_iter()
                    .find(|h| line.contains(h));
                    let actual_heads: Vec<_> = dropped
                        .iter()
                        .copied()
                        .filter(|n| n.contains("head") || n.contains("skull"))
                        .collect();
                    assert_eq!(
                        actual_heads.as_slice(),
                        expected_head.as_slice(),
                        "{line}: got {dropped:?}"
                    );
                    checked += 1;
                }
                "head-case" => {
                    let case = parts[1];
                    game.world
                        .set_game_rule(grief_rule, RuleValue::Bool(case != "griefing-false"));
                    game.world
                        .set_game_rule(mob_drops_rule, RuleValue::Bool(case != "mob-drops-false"));
                    match case {
                        "three-zombies" => {
                            for i in 0..3 {
                                game.summon(
                                    "minecraft:zombie",
                                    [9.0 + f64::from(i) * 0.2, 80.0, 8.5],
                                    Compound::new().with("NoAI", true).with("Health", 1.0_f32),
                                )
                                .unwrap();
                            }
                        }
                        "pig-zombie-skeleton" => {
                            game.summon(
                                "minecraft:pig",
                                [9.0, 80.0, 8.5],
                                Compound::new().with("NoAI", true).with("Health", 1.0_f32),
                            )
                            .unwrap();
                            game.summon(
                                "minecraft:zombie",
                                [9.2, 80.0, 8.5],
                                Compound::new().with("NoAI", true).with("Health", 1.0_f32),
                            )
                            .unwrap();
                            game.summon(
                                "minecraft:skeleton",
                                [9.4, 80.0, 8.5],
                                Compound::new().with("NoAI", true).with("Health", 1.0_f32),
                            )
                            .unwrap();
                        }
                        "totem-zombie-skeleton" => {
                            game.summon(
                                "minecraft:zombie",
                                [9.0, 80.0, 8.5],
                                Compound::new()
                                    .with("NoAI", true)
                                    .with("Health", 1.0_f32)
                                    .with(
                                        "equipment",
                                        Compound::new().with(
                                            "offhand",
                                            Compound::new()
                                                .with("id", "minecraft:totem_of_undying")
                                                .with("count", 1_i32),
                                        ),
                                    ),
                            )
                            .unwrap();
                            game.summon(
                                "minecraft:skeleton",
                                [9.2, 80.0, 8.5],
                                Compound::new().with("NoAI", true).with("Health", 1.0_f32),
                            )
                            .unwrap();
                        }
                        _ => {
                            game.summon(
                                "minecraft:zombie",
                                [9.0, 80.0, 8.5],
                                Compound::new().with("NoAI", true).with("Health", 1.0_f32),
                            )
                            .unwrap();
                        }
                    }
                    game.summon(
                        "minecraft:creeper",
                        [8.5, 80.0, 8.5],
                        Compound::new()
                            .with("powered", case != "uncharged-zombie")
                            .with("ignited", true)
                            .with("Fuse", 1_i16),
                    )
                    .unwrap();
                    for _ in 0..3 {
                        game.tick_entities();
                        game.sweep_entities();
                    }
                    let heads = game
                        .entities
                        .all_slots()
                        .filter(|s| {
                            s.pool() == ITEMS && !game.entities.item(*s).removed && {
                                let name = game.entities.item(*s).stack.item().name();
                                name.contains("head") || name.contains("skull")
                            }
                        })
                        .count();
                    assert_eq!(heads, kv("heads").parse::<usize>().unwrap(), "{line}");
                    checked += 1;
                }
                _ => {}
            }
            game.world.shutdown();
        }
        assert_eq!(checked, 31);
    }

    #[test]
    fn commands_share_one_head_per_charged_creeper() {
        use crate::game::{
            commands::console,
            entity_chunks::tests::{TestWorld, load, open_game},
        };
        use crate::world::chunk::ChunkPos;

        let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let mut game = open_game(&dir.0);
        load(&mut game, ChunkPos { x: 0, z: 0 });
        game.world
            .set_difficulty(glowberry_anvil::Difficulty::Normal);
        console(&mut game, "summon creeper 8 80 8 {powered:1b,NoAI:1b}");
        for kind in ["cow", "zombie", "skeleton"] {
            console(&mut game, &format!("summon {kind} 10 80 8 {{NoAI:1b}}"));
            console(
                &mut game,
                &format!(
                    "damage @e[type={kind},limit=1] 1000 explosion by @e[type=creeper,limit=1]"
                ),
            );
            game.world.tick();
            game.tick_entities();
        }
        let heads: Vec<_> = game
            .entities
            .all_slots()
            .filter(|s| s.pool() == ITEMS)
            .map(|s| game.entities.item(s).stack.item().name())
            .filter(|name| name.ends_with("_head") || name.ends_with("_skull"))
            .collect();
        assert_eq!(heads, ["minecraft:zombie_head"]);
        game.world.shutdown();
    }

    #[test]
    fn skeleton_and_stray_arrows_drop_discs_and_charged_creeper_drops_one_head() {
        use crate::{
            entity::projectile,
            game::{
                entity_chunks::tests::{TestWorld, load, open_game},
                projectiles::Shot,
            },
            world::chunk::ChunkPos,
        };
        use glowberry_anvil::Difficulty;
        use glowberry_nbt::Compound;

        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-creeper-unit-{}", uuid::Uuid::new_v4())),
        );
        let mut game = open_game(&dir.0);
        game.world.set_difficulty(Difficulty::Normal);
        game.world.set_day_time(18_000);
        load(&mut game, ChunkPos { x: 0, z: 0 });
        game.world.forced.set(ChunkPos { x: 0, z: 0 }, true);
        for x in 0..=15 {
            for z in 0..=15 {
                game.world
                    .set_block(BlockPos::new(x, 79, z), block::BEDROCK);
            }
        }
        let discs = tags::item::CREEPER_DROP_MUSIC_DISCS;
        for shooter_kind in ["minecraft:skeleton", "minecraft:stray"] {
            game.entities.remove_where(|_, _| true);
            let creeper = game
                .summon(
                    "minecraft:creeper",
                    [8.5, 80.0, 8.5],
                    Compound::new().with("NoAI", true).with("Health", 1.0_f32),
                )
                .unwrap();
            let shooter = game
                .summon(
                    shooter_kind,
                    [5.5, 80.0, 8.5],
                    Compound::new().with("NoAI", true),
                )
                .unwrap();
            let owner = {
                let m = game.entities.mob(shooter);
                (m.id, m.uuid.as_u128())
            };
            game.launch_projectile(
                &projectile::ARROW,
                Shot {
                    owner,
                    position: [7.5, 80.5, 8.5],
                    direction: [1.0, 0.0, 0.0],
                    inherited: [0.0; 3],
                    speed: 2.0,
                    spread: 0.0,
                    base_damage: 5.0,
                    critical: false,
                    pickup: crate::entity::arrow::Pickup::Disallowed,
                    ammunition: crate::entity::arrow::plain_arrow(),
                    weapon: crate::loot::farm_stack("bow", 1),
                },
            );
            for _ in 0..5 {
                game.tick_entities();
                if game.entities.mob(creeper).health <= 0.0 {
                    break;
                }
            }
            let disc_count = game
                .entities
                .all_slots()
                .filter(|s| {
                    s.pool() == ITEMS
                        && !game.entities.item(*s).removed
                        && discs.contains(game.entities.item(*s).stack.item().0)
                })
                .count();
            assert_eq!(disc_count, 1, "{shooter_kind} should drop one music disc");
        }

        // Charged creeper killing three zombies drops exactly one zombie head.
        game.entities.remove_where(|_, _| true);
        for i in 0..3 {
            game.summon(
                "minecraft:zombie",
                [9.0 + f64::from(i) * 0.2, 80.0, 8.5],
                Compound::new().with("NoAI", true).with("Health", 1.0_f32),
            )
            .unwrap();
        }
        game.summon(
            "minecraft:creeper",
            [8.5, 80.0, 8.5],
            Compound::new()
                .with("powered", true)
                .with("ignited", true)
                .with("Fuse", 1_i16),
        )
        .unwrap();
        for _ in 0..3 {
            game.tick_entities();
            game.sweep_entities();
        }
        let heads = game
            .entities
            .all_slots()
            .filter(|s| {
                s.pool() == ITEMS
                    && !game.entities.item(*s).removed
                    && game.entities.item(*s).stack.item().name() == "minecraft:zombie_head"
            })
            .count();
        assert_eq!(heads, 1);
        game.world.shutdown();
    }
}
