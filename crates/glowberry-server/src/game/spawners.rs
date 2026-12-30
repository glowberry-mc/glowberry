//! Block and cart spawners count down and place mobs while a player is
//! nearby. The saved NBT holds both the timer and the next mob.

use glowberry_data::{
    Aabb, EntityTypeId, block, game_event,
    spawns::{self, Category},
};
use glowberry_light::{Channel, LitChunk};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    encode,
    packets::{
        block::{BlockPos, LevelEvent},
        play::{self, GameMode},
    },
};

use super::{
    Game,
    mobs::SummonError,
    spawning::{comforts, current_shade, monster_light, monster_light_rule},
};
use crate::game::tables::Stage;
use crate::{
    block::Effect,
    block_entity::TickerKind,
    entity::{
        intersects,
        mob::{NaturalSpawn, RegisteredMob, block_at},
        physics,
    },
    world::chunk::ChunkPos,
};

/// Vanilla's values for whatever a spawner's NBT leaves out.
const DEFAULTS: [(&str, i16); 7] = [
    ("Delay", 20),
    ("MinSpawnDelay", 200),
    ("MaxSpawnDelay", 800),
    ("SpawnCount", 4),
    ("MaxNearbyEntities", 6),
    ("RequiredPlayerRange", 16),
    ("SpawnRange", 4),
];
/// Smoke and flames over the spawner.
const SPAWN_PARTICLES: i32 = 2004;
/// Tells a client to restart the spawner's spin.
const DELAY_RESET: u8 = 1;
const SPAWN_POOF: u8 = 20;

struct Settings {
    delay: i32,
    min_delay: i32,
    max_delay: i32,
    count: i32,
    max_nearby: i32,
    player_range: i32,
    spawn_range: i32,
}

impl Settings {
    /// The running timer can exceed a short after a reset.
    fn read(nbt: &Compound) -> Self {
        let [
            delay,
            min_delay,
            max_delay,
            count,
            max_nearby,
            player_range,
            spawn_range,
        ] = DEFAULTS.map(|(key, default)| match nbt.get(key) {
            Some(Tag::Byte(v)) => i32::from(*v),
            Some(Tag::Short(v)) => i32::from(*v),
            Some(Tag::Int(v)) => *v,
            Some(Tag::Long(v)) => *v as i32,
            Some(Tag::Float(v)) => v.floor() as i32,
            Some(Tag::Double(v)) => v.floor() as i32,
            _ => i32::from(default),
        });
        Self {
            delay,
            min_delay,
            max_delay,
            // No more than a save can hold.
            count: count.min(i16::MAX.into()),
            max_nearby,
            player_range,
            spawn_range,
        }
    }
}

/// Whether [`complete`] would add any missing keys to `nbt`.
fn needs_complete(nbt: &Compound) -> bool {
    DEFAULTS.iter().any(|(key, _)| !nbt.contains(key)) || nbt.list("SpawnPotentials").is_none()
}

/// The next mob, if the spawner has settled on one.
fn chosen(nbt: &Compound) -> Option<&Compound> {
    nbt.compound("SpawnData")
        .filter(|data| data.compound("entity").is_some())
}

fn integer(value: &Tag) -> Option<i32> {
    match value {
        Tag::Long(n) => Some(*n as i32),
        n => n.as_double().map(|v| v as i32),
    }
}

/// An entry of the weighted list, unless it can't be read.
fn weighted(entry: &Tag) -> Option<(i32, &Compound)> {
    let entry = entry.as_compound()?;
    let weight = integer(entry.get("weight")?)?;
    let data = entry.compound("data")?;
    (weight >= 0 && data.compound("entity").is_some()).then_some((weight, data))
}

/// Use the saved widths for an item's settings before its first tick.
pub(crate) fn placed_spawner(raw: &Compound, nbt: &mut Compound) {
    for (key, default) in DEFAULTS {
        nbt.insert(key, raw.get(key).and_then(Tag::as_short).unwrap_or(default));
    }
    fn qualify(data: &mut Compound) {
        if let Some(entity) = data.compound_mut("entity")
            && let Some(id) = entity.str("id")
        {
            entity.insert("id", super::normalise_id(id).into_owned());
        }
    }
    if let Some(data) = nbt
        .compound_mut("SpawnData")
        .filter(|d| d.compound("entity").is_some())
    {
        qualify(data);
    } else {
        nbt.remove("SpawnData");
    }
    if nbt
        .list("SpawnPotentials")
        .is_none_or(|entries| entries.iter().any(|e| weighted(e).is_none()))
    {
        nbt.remove("SpawnPotentials");
    } else if let Some(Tag::List(entries)) = nbt.get_mut("SpawnPotentials") {
        for entry in entries.iter_mut() {
            if let Tag::Compound(entry) = entry
                && let Some(data) = entry.compound_mut("data")
            {
                qualify(data);
            }
        }
    }
}

/// Normalise only command inputs. An unrelated edit must leave foreign
/// fields in existing spawn data alone.
pub(crate) fn edit_spawner(nbt: &mut Compound, before: &Compound) {
    if nbt.get("SpawnData") != before.get("SpawnData") {
        let data = nbt
            .remove("SpawnData")
            .and_then(Tag::into_compound)
            .and_then(spawn_data);
        if let Some(data) = data.or_else(|| chosen(before).cloned()) {
            nbt.insert("SpawnData", data);
        }
    }
    if nbt.get("SpawnPotentials") != before.get("SpawnPotentials")
        && let Some(entries) = nbt.remove("SpawnPotentials").and_then(Tag::into_list)
    {
        let valid = entries.into_vec().into_iter().filter_map(|entry| {
            let (weight, _) = weighted(&entry)?;
            let data = spawn_data(entry.into_compound()?.remove("data")?.into_compound()?)?;
            Some(Tag::compound(
                Compound::new().with("data", data).with("weight", weight),
            ))
        });
        nbt.insert("SpawnPotentials", valid.collect::<Vec<_>>());
    }
}

/// Only the initial delay is read as a short. A reset draws a full integer.
pub(crate) fn read_delay(nbt: &mut Compound) {
    if let Some(delay) = nbt.get("Delay").and_then(Tag::as_short) {
        nbt.insert("Delay", delay);
    }
}

/// Save widths are independent of the wider values used while ticking.
pub(crate) fn save_spawner(nbt: &mut Compound) {
    complete(nbt);
    narrow_settings(nbt);
}

pub(crate) fn narrow_settings(nbt: &mut Compound) {
    for (key, default) in DEFAULTS {
        if let Some(value) = nbt.get_mut(key) {
            *value = Tag::Short(value.as_short().unwrap_or(default));
        }
    }
}

fn ordered(fields: Compound) -> Compound {
    let mut entries = fields.into_iter().collect::<Vec<_>>();
    super::commands::hash_order(&mut entries);
    entries.into_iter().collect()
}

fn spawn_data(mut raw: Compound) -> Option<Compound> {
    let mut entity = raw.remove("entity")?.into_compound()?;
    if let Some(id) = entity.remove("id").and_then(Tag::into_str)
        && let Ok(id) = super::tables::identifier(&id)
    {
        entity.insert("id", id.into_owned());
    }
    let mut data = Compound::new();
    if let Some((block, sky)) = light_rules(&raw) {
        let mut rules = Compound::new();
        for (key, (min, max)) in [("block_light_limit", block), ("sky_light_limit", sky)] {
            if min == max {
                rules.insert(key, min);
            } else if (min, max) != (0, 15) {
                rules.insert(key, vec![Tag::Int(min), Tag::Int(max)]);
            }
        }
        data.insert("custom_spawn_rules", rules);
    }
    if let Some(gear) = raw.compound("equipment")
        && let Some(table) = gear
            .str("loot_table")
            .and_then(|id| super::tables::identifier(id).ok())
    {
        let mut equipment = Compound::new();
        let key = "slot_drop_chances";
        if let Some(value) = gear.get(key).and_then(Tag::as_float) {
            equipment.insert(key, value);
        } else if let Some(slots) = gear.compound(key) {
            let mut chances = Compound::new();
            for (slot, chance) in slots.iter() {
                if crate::entity::stand::SLOTS.contains(&slot)
                    && let Some(value) = chance.as_float()
                {
                    chances.insert(slot, value);
                }
            }
            if !chances.is_empty() {
                let first = chances.iter().next()?.1;
                if chances.len() == crate::entity::stand::SLOTS.len()
                    && chances.iter().all(|(_, value)| value == first)
                {
                    equipment.insert(key, first.clone());
                } else {
                    equipment.insert(key, ordered(chances));
                }
            }
        }
        equipment.insert("loot_table", table.into_owned());
        data.insert("equipment", equipment);
    }
    Some(ordered(data.with("entity", ordered(entity))))
}

/// Fills in every setting that `nbt` leaves out.
pub(crate) fn spawner_defaults(nbt: &mut Compound) {
    for (key, default) in DEFAULTS {
        if !nbt.contains(key) {
            nbt.insert(key, default);
        }
    }
}

/// Writes out what vanilla would have saved: every setting, and the weighted
/// list the next mob is picked from.
pub(crate) fn complete(nbt: &mut Compound) {
    spawner_defaults(nbt);
    if nbt.list("SpawnPotentials").is_none() {
        let data = chosen(nbt).cloned().unwrap_or_else(nobody);
        nbt.insert(
            "SpawnPotentials",
            vec![Tag::compound(
                Compound::new().with("data", data).with("weight", 1),
            )],
        );
    }
}

/// What a spawner with nothing to choose from makes.
fn nobody() -> Compound {
    Compound::new().with("entity", Compound::new())
}

type LightRules = ((i32, i32), (i32, i32));

/// The light levels `custom_spawn_rules` allow, all of them if `limit` can't be
/// read. `None` if it asks for a level there isn't.
fn light_limit(limit: Option<&Tag>) -> Option<(i32, i32)> {
    let range = match limit {
        Some(Tag::IntArray(a)) if a.len() == 2 => Some((a[0], a[1])),
        Some(Tag::ByteArray(a)) if a.len() == 2 => Some((a[0].into(), a[1].into())),
        Some(Tag::LongArray(a)) if a.len() == 2 => Some((a[0] as i32, a[1] as i32)),
        Some(Tag::Compound(range)) => range
            .get("min_inclusive")
            .and_then(integer)
            .zip(range.get("max_inclusive").and_then(integer)),
        Some(tag) => match tag.as_list() {
            Some([min, max]) => integer(min).zip(integer(max)),
            Some(_) => None,
            None => integer(tag).map(|level| (level, level)),
        },
        None => None,
    };
    match range.filter(|(min, max)| min <= max) {
        Some((min, max)) => (min >= 0 && max <= 15).then_some((min, max)),
        None => Some((0, 15)),
    }
}

/// The block light and sky light a mob's `custom_spawn_rules` ask for. Rules
/// that can't be read are no rules at all.
pub(super) fn light_rules(data: &Compound) -> Option<LightRules> {
    let rules = data.compound("custom_spawn_rules")?;
    light_limit(rules.get("block_light_limit")).zip(light_limit(rules.get("sky_light_limit")))
}

/// Draws the next mob from the weighted list, if there is one to draw.
fn draw_next(nbt: &Compound, random: &mut impl FnMut(i32) -> i32) -> Option<Compound> {
    let potentials = nbt.list("SpawnPotentials").unwrap_or_default();
    let mut entries = potentials.iter().filter_map(weighted);
    let total = entries
        .clone()
        .try_fold(0_i32, |sum, (weight, _)| sum.checked_add(weight))
        .filter(|&total| total > 0)?;
    let mut roll = random(total);
    entries.find_map(|(weight, data)| {
        roll -= weight;
        (roll < 0).then(|| data.clone())
    })
}

/// Leaves out riders of a kind nobody knows.
fn drop_strangers(entity: &mut Compound) {
    let Some(riders) = entity.list("Passengers") else {
        return;
    };
    let known = riders.iter().filter_map(|rider| {
        let mut rider = rider.as_compound()?.clone();
        EntityTypeId::from_name(rider.str("id")?)?;
        drop_strangers(&mut rider);
        Some(rider.into())
    });
    let known = known.collect::<Vec<Tag>>();
    entity.insert("Passengers", known);
}

fn turn_riders(entity: &mut Compound, yaw: &mut impl FnMut() -> f32) {
    let Some(mut riders) = entity.list("Passengers").map(<[Tag]>::to_vec) else {
        return;
    };
    for rider in &mut riders {
        if let Tag::Compound(rider) = rider {
            let mut turned = (**rider).clone();
            turned.insert("Rotation", vec![Tag::Float(yaw()), Tag::Float(0.0)]);
            turn_riders(&mut turned, yaw);
            *rider = turned.into();
        }
    }
    entity.insert("Passengers", riders);
}

impl Game {
    /// An egg changes only the next entity id. A weighted list still takes
    /// over on the next reset, and the current countdown keeps running.
    pub(super) fn change_spawner(&mut self, pos: BlockPos, kind: EntityTypeId) -> bool {
        if self.world.ticker_nbt(pos, TickerKind::Spawner).is_none() {
            self.world.set_block_entity(
                pos,
                crate::block_entity::BlockEntityData::Unmodelled(Box::new(
                    Compound::new().with("id", "minecraft:mob_spawner"),
                )),
            );
        }
        let Some(nbt) = self.world.ticker_nbt_mut(pos, TickerKind::Spawner) else {
            return false;
        };
        if nbt.compound("SpawnData").is_none() {
            nbt.insert("SpawnData", Compound::new());
        }
        let data = nbt.compound_mut("SpawnData").unwrap();
        if data.compound("entity").is_none() {
            data.insert("entity", Compound::new());
        }
        data.compound_mut("entity")
            .unwrap()
            .insert("id", kind.name());
        complete(nbt);
        self.send_block_entity(pos);
        let mut level = blocks!(self);
        let state = level.block(pos);
        level.emit_game_event(pos, glowberry_data::game_event::BLOCK_CHANGE, state);
        true
    }

    pub(super) fn tick_spawners(&mut self) {
        let monsters = self
            .world
            .game_rules()
            .get_bool("minecraft:spawner_blocks_work", true);
        for (pos, kind) in self.world.nbt_ticker_positions() {
            match kind {
                TickerKind::Spawner if monsters => self.tick_spawner(pos, None),
                TickerKind::Spawner => {}
                TickerKind::TrialSpawner => self.tick_trial_spawner(pos),
                TickerKind::Vault => self.tick_vault(pos),
            }
        }
    }

    fn spawner_data(&self, pos: BlockPos, cart: Option<crate::entity::Slot>) -> Option<&Compound> {
        match cart {
            Some(slot) => self.entities.cart(slot).data(),
            None => self.world.ticker_nbt(pos, TickerKind::Spawner),
        }
    }

    fn spawner_data_mut(
        &mut self,
        pos: BlockPos,
        cart: Option<crate::entity::Slot>,
    ) -> Option<&mut Compound> {
        match cart {
            Some(slot) => Some(self.entities.cart_mut(slot).data_mut()),
            None => self.world.ticker_nbt_mut(pos, TickerKind::Spawner),
        }
    }

    pub(super) fn tick_spawner(&mut self, pos: BlockPos, cart: Option<crate::entity::Slot>) {
        if cart.is_some()
            && !self
                .world
                .game_rules()
                .get_bool("minecraft:spawner_blocks_work", true)
        {
            return;
        }
        let read = self.spawner_data(pos, cart);
        // Read only until a player is near: taking the NBT to change makes
        // a save under way copy the chunk first.
        let empty = Compound::new();
        let nbt = read.unwrap_or(&empty);
        let settings = Settings::read(nbt);
        let fill_defaults = needs_complete(nbt);
        let centre = [pos.x, pos.y, pos.z].map(|axis| f64::from(axis) + 0.5);
        let range = f64::from(settings.player_range);
        let near = self.players.iter().any(|player| {
            !player.vitals.is_dead()
                && player.game_mode != GameMode::Spectator
                && (0..3)
                    .map(|axis| (player.position[axis] - centre[axis]).powi(2))
                    .sum::<f64>()
                    <= range * range
        });
        if !near {
            return;
        }
        if fill_defaults {
            let Some(nbt) = self.spawner_data_mut(pos, cart) else {
                return;
            };
            complete(nbt);
        }
        let mut delay = settings.delay;
        if delay == -1 {
            delay = self.restart_spawner(pos, cart);
        }
        if delay > 0 {
            if let Some(nbt) = self.spawner_data_mut(pos, cart) {
                nbt.insert("Delay", delay - 1);
            }
            return;
        }

        let data = self.settle_spawner(pos, cart);
        let mut spawned = false;
        let mut crowd = None;
        for _ in 0..settings.count.max(0) {
            match self.spawner_attempt(pos, &settings, &data, &mut crowd) {
                Attempt::Spawned => {
                    spawned = true;
                    crowd = None;
                }
                Attempt::Blocked => {}
                Attempt::Crowded => {
                    self.restart_spawner(pos, cart);
                    return;
                }
            }
        }
        if spawned {
            self.restart_spawner(pos, cart);
        }
    }

    /// The mob a spawner is about to make. One that has none yet draws it now.
    fn settle_spawner(&mut self, pos: BlockPos, cart: Option<crate::entity::Slot>) -> Compound {
        let nbt = self.spawner_data(pos, cart);
        if let Some(data) = nbt.and_then(chosen) {
            return data.clone();
        }
        let next = nbt
            .cloned()
            .and_then(|nbt| draw_next(&nbt, &mut |total| self.spawning.random.below(total)));
        let data = next.unwrap_or_else(nobody);
        if let Some(nbt) = self.spawner_data_mut(pos, cart) {
            nbt.insert("SpawnData", data.clone());
        }
        data
    }

    /// One try at placing a mob. Where it goes is drawn around the spawner
    /// unless the mob's data names a spot. `crowd` is how many of its kind are
    /// near, once a try has counted them.
    fn spawner_attempt(
        &mut self,
        pos: BlockPos,
        settings: &Settings,
        data: &Compound,
        crowd: &mut Option<i32>,
    ) -> Attempt {
        let Some(entity) = data.compound("entity") else {
            return Attempt::Crowded;
        };
        let Some(type_id) = entity.str("id").and_then(EntityTypeId::from_name) else {
            return Attempt::Crowded;
        };
        let spread = f64::from(settings.spawn_range);
        let Some(ty) = self.world.mob_registry().get(type_id) else {
            return self.spawner_thing(pos, settings, entity, type_id, crowd);
        };
        let Some(at) = self.spawner_point(pos, spread, entity) else {
            return Attempt::Blocked;
        };
        let (width, height) = ty.dimensions();
        let radius = f64::from(width) * 0.5;
        let area = Aabb {
            min: [at[0] - radius, at[1], at[2] - radius],
            max: [at[0] + radius, at[1] + f64::from(height), at[2] + radius],
        };
        if physics::is_stuck(&self.world, &area) || !self.spawner_allows(ty, at, light_rules(data))
        {
            return Attempt::Blocked;
        }

        // A solid shell in the way rejects the attempt before the yaw draw.
        // Even touching its top or bottom counts here.
        if ty.hooks().anchored.is_some() {
            let mut blocked = false;
            self.entities.visit_sections(&area, |slot| {
                if slot.is_mob() {
                    let mob = self.entities.mob(slot);
                    if mob.ty.hooks.anchored.is_some() && mob.health > 0. {
                        let mut body = mob.bbox();
                        body.min[1] = body.min[1].next_down();
                        body.max[1] = body.max[1].next_up();
                        blocked |= intersects(&area, &body);
                    }
                }
            });
            if blocked {
                return Attempt::Blocked;
            }
        }
        let crowd = *crowd.get_or_insert_with(|| self.spawner_crowd(pos, settings, type_id));
        if crowd >= settings.max_nearby {
            return Attempt::Crowded;
        }

        let slot = match self.spawner_mob(ty, at, entity, data, false) {
            Ok(slot) => slot,
            Err(refused) => return refused,
        };
        let id = self.entities.mob(slot).id;
        self.spawner_flames(pos, at, self.entity_cause(slot));
        self.broadcast_entity(
            id,
            encode(&play::EntityEvent {
                entity_id: id,
                event: SPAWN_POOF,
            }),
        );
        Attempt::Spawned
    }

    fn spawner_flames(
        &mut self,
        pos: BlockPos,
        at: [f64; 3],
        cause: crate::world::vibrations::Cause,
    ) {
        self.apply_effects([Effect::Event {
            except: None,
            event: LevelEvent {
                event: SPAWN_PARTICLES,
                pos,
                data: 0,
                global: false,
            },
        }]);
        let at = at.map(|axis| axis.floor() + 0.5);
        self.world
            .caused_event(&self.rules, game_event::ENTITY_PLACE, at, false, cause);
    }

    /// How many of a kind are near a spawner.
    fn spawner_crowd(&self, pos: BlockPos, settings: &Settings, kind: EntityTypeId) -> i32 {
        let spread = f64::from(settings.spawn_range);
        // Negative ranges reverse the corners of the crowd box.
        let spread = spread.max(-spread - 1.0);
        let near = Aabb {
            min: [pos.x, pos.y, pos.z].map(|axis| f64::from(axis) - spread),
            max: [pos.x, pos.y, pos.z].map(|axis| f64::from(axis) + 1.0 + spread),
        };
        let mut nearby = 0;
        self.entities.visit_sections(&near, |slot| {
            let same = if slot.is_mob() {
                self.entities.mob(slot).type_id == kind
            } else {
                self.entities.description(slot).0 == kind.name()
            };
            let inside = same
                && self
                    .entities
                    .bounds(slot)
                    .is_some_and(|area| intersects(&near, &area));
            nearby += i32::from(inside);
        });
        nearby
    }

    /// One try at placing something that isn't a mob, such as primed TNT.
    fn spawner_thing(
        &mut self,
        pos: BlockPos,
        settings: &Settings,
        entity: &Compound,
        kind: EntityTypeId,
        crowd: &mut Option<i32>,
    ) -> Attempt {
        let Some(name) = self.summonable_name(kind.name()) else {
            return Attempt::Crowded;
        };
        let Some(at) = self.spawner_point(pos, f64::from(settings.spawn_range), entity) else {
            return Attempt::Blocked;
        };
        let mut random = self.spawning.random.clone();
        let yaw = random.next_f32() * 360.;
        let mut entity = entity.clone();
        entity.insert("Rotation", vec![Tag::Float(yaw), Tag::Float(0.)]);
        drop_strangers(&mut entity);
        // Counted before it and its riders join the ones that are near.
        let crowd = *crowd.get_or_insert_with(|| self.spawner_crowd(pos, settings, kind));
        let mut placed = self.summon_command(name, at, Some(entity.clone()));
        let twin = matches!(placed, Err(SummonError::DuplicateUuid));
        if placed.is_err() {
            // A twin still has to fit before anybody asks who it is, and what
            // can't carry its riders here goes without them.
            entity.remove("UUID");
            entity.remove("Passengers");
            placed = self.summon_command(name, at, Some(entity));
        }
        // An empty stack is already marked removed. Its item still has
        // to fit, and a successful attempt still counts towards the reset.
        if let Ok(slot) = placed
            && self.entities.removed(slot)
        {
            self.entities
                .remove_where(|entities, other| entities.root(other) == slot);
            placed = Err(SummonError::InvalidData);
        }
        let area = placed.as_ref().map_or_else(
            |_| {
                let [x, y, z] = at;
                Some(Aabb {
                    min: [x - 0.125, y, z - 0.125],
                    max: [x + 0.125, y + 0.25, z + 0.125],
                })
            },
            |&slot| self.entities.bounds(slot),
        );
        let refused = if area.is_some_and(|area| physics::is_stuck(&self.world, &area)) {
            Some(Attempt::Blocked)
        } else if crowd >= settings.max_nearby {
            Some(Attempt::Crowded)
        } else if twin {
            self.spawning.random = random.clone();
            Some(Attempt::Crowded)
        } else {
            None
        };
        if let Some(refused) = refused {
            if let Ok(slot) = placed {
                self.entities
                    .remove_where(|entities, other| entities.root(other) == slot);
            }
            return refused;
        }
        self.spawning.random = random;
        self.spawner_flames(pos, at, Default::default());
        Attempt::Spawned
    }

    /// Where a spawner tries next: a spot drawn around the block, unless the
    /// mob's data names one.
    pub(super) fn spawner_point(
        &mut self,
        pos: BlockPos,
        spread: f64,
        entity: &Compound,
    ) -> Option<[f64; 3]> {
        let named = entity.list("Pos").and_then(|list| match list {
            [x, y, z] => Some([x.as_double()?, y.as_double()?, z.as_double()?]),
            _ => None,
        });
        let point = named.unwrap_or_else(|| {
            let x = f64::from(pos.x)
                + (self.spawning.random.next_f64() - self.spawning.random.next_f64()) * spread
                + 0.5;
            let y = f64::from(pos.y + self.spawning.random.below(3) - 1);
            let z = f64::from(pos.z)
                + (self.spawning.random.next_f64() - self.spawning.random.next_f64()) * spread
                + 0.5;
            [x, y, z]
        });
        // Keep invalid positions away from collision and section arithmetic.
        point
            .iter()
            .all(|v| v.abs() <= 30_000_000.)
            .then_some(point)
    }

    /// Places the mob a spawner's `data` describes and dresses it from the
    /// equipment table, if the data names one. Trial spawners let any mob be.
    pub(super) fn spawner_mob(
        &mut self,
        ty: RegisteredMob,
        at: [f64; 3],
        entity: &Compound,
        data: &Compound,
        trial: bool,
    ) -> Result<crate::entity::Slot, Attempt> {
        let yaw = self.spawning.random.next_f32() * 360.0;
        let mut entity = entity.clone();
        if trial {
            // Riders each face their own way.
            turn_riders(&mut entity, &mut || self.spawning.random.next_f32() * 360.0);
        } else if light_rules(data).is_none()
            && !comforts(
                &self.world,
                block_at(at),
                ty.comfort(),
                current_shade(&self.world),
            )
        {
            return Err(Attempt::Blocked);
        }
        let area = ty.initial_box(at);
        if !ty.hooks().elbows_in && super::spawning::mob_obstructs(&self.entities, &area)
            || self.players.iter().any(|player| {
                player.game_mode != GameMode::Spectator
                    && !player.vitals.is_dead()
                    && intersects(&area, &player.hitbox())
            })
        {
            return Err(Attempt::Blocked);
        }
        let slot = if entity.len() == 1 {
            self.spawn_single(ty, at, yaw, super::spawning::Origin::Spawner)
        } else {
            entity.insert("Rotation", vec![Tag::Float(yaw), Tag::Float(0.0)]);
            drop_strangers(&mut entity);
            let Ok(slot) = self.summon_command(ty.id().name(), at, Some(entity)) else {
                return Err(Attempt::Crowded);
            };
            slot
        };
        if let Some(gear) = data.compound("equipment")
            && let Some(table) = gear.str("loot_table")
        {
            let stage = Stage::mob(&self.players, &self.entities, slot);
            let mob = self.entities.mob(slot);
            let stacks = crate::loot::entity_roll(&mut self.world, table, mob, stage);
            let mob = self.entities.mob_mut(slot);
            for stack in stacks {
                use glowberry_data::EquipmentSlot;
                let name = match crate::inventory::equipment_slot(&stack) {
                    Some(EquipmentSlot::Head) => "head",
                    Some(EquipmentSlot::Chest) => "chest",
                    Some(EquipmentSlot::Legs) => "legs",
                    Some(EquipmentSlot::Feet) => "feet",
                    Some(EquipmentSlot::Offhand) => "offhand",
                    Some(EquipmentSlot::Body) => "body",
                    Some(EquipmentSlot::Saddle) => "saddle",
                    _ => "mainhand",
                };
                let chance = gear
                    .float("slot_drop_chances")
                    .or_else(|| gear.compound("slot_drop_chances")?.float(name));
                mob.set_equipment(name, &stack, chance);
            }
        }
        Ok(slot)
    }

    /// Ordinary spawners use the species' Peaceful rule. Custom light
    /// limits replace placement checks and exclude the whole monster group
    /// on Peaceful.
    pub(super) fn spawner_allows(
        &mut self,
        ty: RegisteredMob,
        at: [f64; 3],
        rules: Option<LightRules>,
    ) -> bool {
        if !ty.can_hatch(self.world.difficulty())
            || (rules.is_some()
                && spawns::category(ty.id()) == Some(Category::Monster)
                && self.world.difficulty() == glowberry_anvil::Difficulty::Peaceful)
        {
            return false;
        }
        let pos = BlockPos::new(
            at[0].floor() as i32,
            at[1].floor() as i32,
            at[2].floor() as i32,
        );
        if let Some((block, sky)) = rules {
            let Some(chunk) = self.world.loaded(ChunkPos::of_block(pos)) else {
                return false;
            };
            let accepts = |(min, max): (i32, i32), channel| {
                let level = i32::from(chunk.light().level(
                    channel,
                    (pos.x & 15) as usize,
                    pos.y,
                    (pos.z & 15) as usize,
                ));
                let level = if matches!(channel, Channel::Sky) {
                    (level - i32::from(self.world.sky_darken())).max(0)
                } else {
                    level
                };
                (min..=max).contains(&level)
            };
            return accepts(block, Channel::Block) && accepts(sky, Channel::Sky);
        }
        self.spawner_placement(ty, pos)
    }

    /// The species rule for a spawner, separate from the spawner's own
    /// difficulty check and any custom light limits.
    pub(super) fn spawner_placement(&mut self, ty: RegisteredMob, pos: BlockPos) -> bool {
        match ty.natural_spawn() {
            Some(NaturalSpawn::NetherMonster { .. }) => {
                return self.world.block(BlockPos::new(pos.x, pos.y - 1, pos.z))
                    != block::NETHER_WART_BLOCK;
            }
            Some(NaturalSpawn::Bat) => {
                return super::spawning::bat_spawn(
                    &self.world,
                    pos,
                    current_shade(&self.world),
                    &mut self.spawning.random,
                );
            }
            Some(NaturalSpawn::Ghast) => {
                return self.spawning.random.below(20) == 0
                    && ty.has_spawn_ground(self.world.block(BlockPos::new(
                        pos.x,
                        pos.y - 1,
                        pos.z,
                    )));
            }
            // `comforts` looks at the ground.
            Some(NaturalSpawn::Ocelot) => return self.spawning.random.below(3) != 0,
            Some(NaturalSpawn::LavaCreature) => {
                return crate::entity::mob::vanilla::strider::has_open_column(
                    &self.world,
                    pos,
                    self.world.max_y(),
                );
            }
            Some(NaturalSpawn::Animal { ground_tag }) => {
                if ty.hooks().beach && !super::spawning::on_beach(pos.y, self.world.sea_level()) {
                    return false;
                }
                let below = self.world.block(BlockPos::new(pos.x, pos.y - 1, pos.z));
                let Some(chunk) = self.world.loaded(ChunkPos::of_block(pos)) else {
                    return false;
                };
                let light = chunk.light();
                let (lx, lz) = ((pos.x & 15) as usize, (pos.z & 15) as usize);
                return super::spawning::animal_allows(
                    ground_tag,
                    below,
                    light.level(Channel::Sky, lx, pos.y, lz),
                    light.level(Channel::Block, lx, pos.y, lz),
                );
            }
            Some(
                NaturalSpawn::Monster { .. }
                | NaturalSpawn::Exposed { .. }
                | NaturalSpawn::Submerged { .. },
            ) => {}
            Some(NaturalSpawn::Water(species)) => {
                let column =
                    [-1, 0, 1].map(|dy| self.world.block(BlockPos::new(pos.x, pos.y + dy, pos.z)));
                return super::spawning::water_spawn(
                    species,
                    pos.y - self.world.sea_level(),
                    column,
                    || self.world.brightness(pos),
                    || self.world.biome([pos.x, pos.y, pos.z]),
                );
            }
            Some(NaturalSpawn::Guardian) => {
                return (self.spawning.random.below(20) == 0 || !self.world.sees_sky(pos))
                    && self.world.block(pos).data().fluid.is_water();
            }
            None if ty.hooks().dark_spawner
                || ty.despawns_on_peaceful() && !ty.hooks().lit_spawner => {}
            _ => return true,
        }
        let shade = current_shade(&self.world);
        let rule = monster_light_rule(self.world.dimension());
        let Some(chunk) = self.world.loaded(ChunkPos::of_block(pos)) else {
            return false;
        };
        let level = |channel| {
            chunk
                .light()
                .level(channel, (pos.x & 15) as usize, pos.y, (pos.z & 15) as usize)
        };
        let dark = monster_light(
            level(Channel::Sky),
            || level(Channel::Block),
            shade,
            &mut self.spawning.random,
            rule,
        );
        if !dark && matches!(ty.natural_spawn(), Some(NaturalSpawn::Submerged { .. })) {
            // Its biome roll, which a spawner makes nothing of.
            self.spawning.random.below(1);
        }
        dark
    }

    /// Starts the wait for the next spawn: a random time between the
    /// spawner's minimum and maximum, and then the next mob drawn from its
    /// weighted list, if it has one. Returns the new delay.
    fn restart_spawner(&mut self, pos: BlockPos, cart: Option<crate::entity::Slot>) -> i32 {
        let nbt = match cart {
            Some(slot) => Some(self.entities.cart_mut(slot).data_mut()),
            None => self.world.ticker_nbt_mut(pos, TickerKind::Spawner),
        };
        let Some(nbt) = nbt else {
            return 0;
        };
        complete(nbt);
        let settings = Settings::read(nbt);
        let delay = if settings.max_delay <= settings.min_delay {
            settings.min_delay
        } else {
            let span = settings.max_delay.saturating_sub(settings.min_delay);
            settings.min_delay + self.spawning.random.below(span)
        };
        nbt.insert("Delay", delay);
        // Keep the current spawn data if the list has nothing to draw.
        let next = draw_next(nbt, &mut |total| self.spawning.random.below(total));
        if let Some(data) = next {
            nbt.insert("SpawnData", data);
        } else if chosen(nbt).is_none() {
            nbt.insert("SpawnData", nobody());
        }
        if let Some(slot) = cart {
            let id = self.entities.cart(slot).id;
            self.broadcast_entity(
                id,
                encode(&play::EntityEvent {
                    entity_id: id,
                    event: DELAY_RESET,
                }),
            );
        } else {
            self.send_block_event(pos, DELAY_RESET, 0);
        }
        delay
    }
}

pub(super) enum Attempt {
    Spawned,
    /// Nothing there: no room, or the light or difficulty is wrong.
    Blocked,
    /// Too many of its kind nearby, or the world refused it. The spawner
    /// gives up until its next delay is over.
    Crowded,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawner_trials_match_vanilla() {
        use crate::game::commands::probe_tag;
        use crate::{
            block_entity::BlockEntityData,
            game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        };
        let Some(path) = std::env::var_os("GLOWBERRY_CATEGORY_TRACE") else {
            return;
        };
        let trace = std::fs::read_to_string(path).unwrap();
        let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let mut game = open_game(&dir.0);
        let pos = BlockPos::new(8, 160, 8);
        load(&mut game, ChunkPos::of_block(pos));
        join_probe(&mut game, [8.5, 160., 5.]);
        for x in 5..=11 {
            for z in 5..=11 {
                game.world.set_block(BlockPos::new(x, 159, z), block::STONE);
            }
        }
        game.world.set_block(pos, block::SPAWNER);
        let mut cases = 0;
        let mut failures = 0;
        let mut obstacle: Option<[f64; 3]> = None;
        for row in trace
            .lines()
            .filter(|row| row.starts_with("trial ") || row.starts_with("obstacle "))
        {
            let f = row.split_whitespace().collect::<Vec<_>>();
            if f[0] == "obstacle" {
                obstacle = Some([f[1].parse().unwrap(), 160., f[2].parse().unwrap()]);
                continue;
            }
            game.entities.remove_where(|_, slot| slot.is_mob());
            if let Some(at) = obstacle.take() {
                game.summon(
                    "minecraft:cow",
                    at,
                    glowberry_nbt::Compound::new().with("NoAI", true),
                )
                .expect("obstacle cow");
            }
            let difficulty = if f[1] == "hard" {
                glowberry_anvil::Difficulty::Hard
            } else {
                glowberry_anvil::Difficulty::Normal
            };
            if game.world.difficulty() != difficulty {
                game.world.set_difficulty(difficulty);
            }
            let mut nbt = probe_tag(f[3]);
            nbt.insert("id", "minecraft:mob_spawner");
            game.world
                .set_block_entity(pos, BlockEntityData::from_nbt(Box::new(nbt)));
            game.spawning.random.reseed(f[2].parse().unwrap());
            game.tick_spawners();
            let delay = game
                .world
                .ticker_nbt(pos, TickerKind::Spawner)
                .unwrap()
                .int("Delay")
                .unwrap();
            let next = game.spawning.random.next_i32();
            let actual = game
                .entities
                .mob_slots()
                .filter_map(|slot| {
                    let mob = game.entities.mob(slot);
                    if mob.type_id.name() != "minecraft:zombie" {
                        return None;
                    }
                    let data = |key: &str| {
                        mob.extra
                            .as_deref()
                            .and_then(|n| n.compound(key))
                            .cloned()
                            .unwrap_or_default()
                    };
                    Some((
                        mob.pos,
                        mob.age < 0,
                        data("equipment"),
                        data("drop_chances"),
                    ))
                })
                .collect::<Vec<_>>();
            let expected = f[6..]
                .chunks(6)
                .map(|fields| {
                    (
                        [0, 1, 2].map(|i| fields[i].parse::<f64>().unwrap()),
                        fields[3] == "true",
                        probe_tag(fields[4]),
                        probe_tag(fields[5]),
                    )
                })
                .collect::<Vec<_>>();
            if actual != expected
                || delay != f[4].parse::<i32>().unwrap()
                || next != f[5].parse::<i32>().unwrap()
            {
                failures += 1;
                eprintln!(
                    "{} {} got {delay} {next} {actual:?} expected {row}",
                    f[1], f[2]
                );
            }
            cases += 1;
        }
        assert!(cases > 0);
        assert_eq!(failures, 0, "of {cases}");
        game.world.shutdown();
    }

    #[test]
    fn ordinary_spawners_match_vanilla() {
        use crate::{
            block_entity::BlockEntityData,
            game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        };
        let Some(path) = std::env::var_os("GLOWBERRY_CATEGORY_TRACE") else {
            return;
        };
        let trace = std::fs::read_to_string(path).unwrap();
        let mut cases = 0;
        for row in trace
            .lines()
            .filter_map(|line| line.strip_prefix("spawner "))
        {
            let fields = row.split_whitespace().collect::<Vec<_>>();
            let scenario = fields[0];
            let dir = TestWorld(
                std::env::temp_dir().join(format!("glowberry-spawner-{}", uuid::Uuid::new_v4())),
            );
            let mut game = open_game(&dir.0);
            let pos = BlockPos::new(8, 160, 8);
            load(&mut game, ChunkPos::of_block(pos));
            game.world
                .set_day_time(if scenario == "midnight" { 18000 } else { 6000 });
            game.world.step_time_and_weather();
            if scenario == "storm" {
                game.world.set_weather(0, 1200, true, true);
                for _ in 0..100 {
                    game.world.step_time_and_weather();
                }
            }
            game.world.set_difficulty(if scenario == "peaceful" {
                glowberry_anvil::Difficulty::Peaceful
            } else {
                glowberry_anvil::Difficulty::Normal
            });
            join_probe(&mut game, [8.5, 160., 5.]);
            match scenario {
                "solid" => {
                    game.world
                        .set_block(BlockPos::new(10, 160, 8), block::STONE);
                }
                "near" | "outside" | "husk" => {
                    let (kind, x) = match scenario {
                        "near" => ("minecraft:zombie", 13.2),
                        "outside" => ("minecraft:zombie", 13.4),
                        _ => ("minecraft:husk", 12.),
                    };
                    game.summon(kind, [x, 160., 8.5], Compound::new()).unwrap();
                }
                _ => {}
            }
            let mut nbt = crate::game::commands::probe_tag(fields[4]);
            nbt.insert("id", "minecraft:mob_spawner");
            game.world.set_block(pos, block::SPAWNER);
            game.world
                .set_block_entity(pos, BlockEntityData::from_nbt(Box::new(nbt)));
            game.tick_spawners();
            let spawned = game
                .entities
                .mob_slots()
                .map(|slot| game.entities.mob(slot))
                .filter(|mob| mob.pos == [10.5, 160., 8.5])
                .collect::<Vec<_>>();
            assert_eq!(spawned.len(), fields[1].parse::<usize>().unwrap(), "{row}");
            let item = "minecraft:diamond_sword";
            assert_eq!(
                spawned
                    .iter()
                    .any(|mob| mob.equipment("mainhand").item().name() == item),
                fields[2] == "true",
                "{row}"
            );
            assert_eq!(
                game.world
                    .ticker_nbt(pos, TickerKind::Spawner)
                    .unwrap()
                    .int("Delay"),
                fields[3].parse().ok(),
                "{row}"
            );
            game.world.shutdown();
            cases += 1;
        }
        assert!(cases > 0);
    }

    /// Enough light keeps a monster away, unless the spawner
    /// has light rules of its own, and a wolf off the grass wants the light.
    #[test]
    fn endermen_accept_open_end_sky_but_still_need_dark_blocks() {
        use crate::game::{
            commands::probe_tag,
            dragon_fight::tests::{stand, test_world, visit},
            entity_chunks::tests::load,
        };
        let dir = test_world();
        let (mut game, _rx) = visit(&dir, 3);
        game.enter(crate::world::Dimension::End);
        stand(&mut game, [512.5, 70., 3.5]);
        load(&mut game, ChunkPos { x: 32, z: 0 });
        game.world
            .set_difficulty(glowberry_anvil::Difficulty::Normal);
        let pos = BlockPos::new(514, 70, 3);
        game.world
            .set_block(BlockPos::new(517, 69, 3), block::STONE);
        for (light, count) in [(block::SEA_LANTERN, 0), (block::AIR, 1)] {
            game.world.set_block(BlockPos::new(517, 74, 3), light);
            game.world.set_block(pos, block::SPAWNER);
            let tag = probe_tag(
                "{id:'minecraft:mob_spawner',Delay:0s,SpawnCount:64s,SpawnData:{entity:{id:'minecraft:enderman',Pos:[517.5d,70d,3.5d],NoAI:1b}}}",
            );
            game.world.set_block_entity(
                pos,
                crate::block_entity::BlockEntityData::from_nbt(Box::new(tag)),
            );
            game.world.settle_test_light();
            game.tick_spawners();
            assert_eq!(game.entities.mob_slots().count(), count);
        }
    }

    #[test]
    fn a_spawner_minds_the_light_its_mob_likes() {
        use crate::{
            block_entity::BlockEntityData,
            game::{
                commands::{console, probe_tag},
                entity_chunks::tests::{TestWorld, join_probe, load, open_game},
            },
        };
        let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let mut game = open_game(&dir.0);
        let pos = BlockPos::new(8, 160, 8);
        for (x, z) in (-1..=1).flat_map(|x| (-1..=1).map(move |z| (x, z))) {
            load(&mut game, ChunkPos { x, z });
        }
        join_probe(&mut game, [8.5, 160., 5.]);
        game.world
            .set_difficulty(glowberry_anvil::Difficulty::Normal);
        for rule in ["spawn_mobs", "advance_time"] {
            console(&mut game, &format!("gamerule {rule} false"));
        }
        console(&mut game, "fill 3 159 3 13 163 13 stone hollow");
        let anything = "custom_spawn_rules:{},";
        for (light, rules, mob, floor, spawns) in [
            (11, "", "blaze", "stone", true),
            (12, "", "blaze", "stone", false),
            (12, anything, "blaze", "stone", true),
            (11, "", "wolf", "snow_block", false),
            (12, "", "wolf", "snow_block", true),
            (9, "", "wolf", "grass_block", true),
        ] {
            console(&mut game, &format!("fill 4 159 4 12 159 12 {floor}"));
            console(
                &mut game,
                &format!("fill 4 160 4 12 162 12 light[level={light}]"),
            );
            game.world.set_block(pos, block::SPAWNER);
            game.world.settle_test_light();
            let nbt = format!(
                "{{id:\"minecraft:mob_spawner\",Delay:0s,SpawnCount:200s,SpawnRange:3s,SpawnData:{{{rules}entity:{{id:{mob}}}}}}}"
            );
            game.world
                .set_block_entity(pos, BlockEntityData::from_nbt(Box::new(probe_tag(&nbt))));
            game.tick_spawners();
            let any = game.entities.mob_slots().next().is_some();
            assert_eq!(any, spawns, "{mob} on {floor} in light {light} {rules}");
            game.entities.remove_where(|_, slot| slot.is_mob());
        }
    }

    /// Every number as large or small as it can be, one key at a time and all
    /// at once. A turn has to end, and soon.
    #[test]
    fn a_spawner_gets_through_any_number() {
        use crate::{
            block_entity::BlockEntityData,
            game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        };
        let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let mut game = open_game(&dir.0);
        let pos = BlockPos::new(8, 160, 8);
        for (x, z) in (-1..=1).flat_map(|x| (-1..=1).map(move |z| (x, z))) {
            load(&mut game, ChunkPos { x, z });
        }
        join_probe(&mut game, [8.5, 160., 5.]);
        game.world.set_block(pos, block::SPAWNER);
        let pig = || Compound::new().with("entity", Compound::new().with("id", "minecraft:pig"));
        let sets = DEFAULTS
            .map(|(key, _)| vec![key])
            .into_iter()
            .chain([DEFAULTS.map(|(key, _)| key).to_vec()]);
        for keys in sets {
            for value in [
                Tag::Int(i32::MAX),
                Tag::Int(i32::MIN),
                Tag::Long(i64::MAX),
                Tag::Double(f64::NAN),
                Tag::Double(1e300),
            ] {
                let mut nbt = Compound::new()
                    .with("id", "minecraft:mob_spawner")
                    .with("Delay", 0_i16)
                    .with("SpawnData", pig());
                for key in &keys {
                    nbt.insert(*key, value.clone());
                }
                game.world
                    .set_block_entity(pos, BlockEntityData::from_nbt(Box::new(nbt)));
                for _ in 0..3 {
                    game.tick_spawners();
                }
                let settings =
                    Settings::read(game.world.ticker_nbt(pos, TickerKind::Spawner).unwrap());
                assert!(settings.count <= i32::from(i16::MAX), "{keys:?} {value:?}");
                game.entities.remove_where(|_, _| true);
            }
        }
    }

    /// The riders of a cart that isn't let in go with it.
    #[test]
    fn a_refused_cart_takes_its_riders_along() {
        use crate::{
            block_entity::BlockEntityData,
            game::{
                commands::probe_tag,
                entity_chunks::tests::{TestWorld, join_probe, load, open_game},
            },
        };
        let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let mut game = open_game(&dir.0);
        let pos = BlockPos::new(8, 160, 8);
        for (x, z) in (-1..=1).flat_map(|x| (-1..=1).map(move |z| (x, z))) {
            load(&mut game, ChunkPos { x, z });
        }
        join_probe(&mut game, [8.5, 160., 5.]);
        game.world.set_block(pos, block::SPAWNER);
        for (extra, entity, stay) in [
            // The spawner itself is in the way.
            ("", "Pos:[8.5d,160d,8.5d]", 0),
            ("MaxNearbyEntities:0s", "Pos:[8.5d,162d,8.5d]", 0),
            // The first is in the next one's way only by name.
            ("", "Pos:[8.5d,162d,8.5d],UUID:[I;1,2,3,4]", 2),
        ] {
            let nbt = format!(
                "{{id:\"minecraft:mob_spawner\",Delay:0s,SpawnCount:3s,{extra}{}SpawnData:{{entity:{{id:minecart,{entity},Passengers:[{{id:cow}}]}}}}}}",
                if extra.is_empty() { "" } else { "," },
            );
            game.world
                .set_block_entity(pos, BlockEntityData::from_nbt(Box::new(probe_tag(&nbt))));
            game.tick_spawners();
            assert_eq!(game.entities.all_slots().count(), stay, "{extra} {entity}");
            game.entities.remove_where(|_, _| true);
        }
    }

    #[test]
    fn a_spawner_seats_a_pig_on_primed_tnt_and_leaves_a_tagged_skeleton_unarmed() {
        use crate::block_entity::BlockEntityData;
        use crate::game::{
            commands::{console, probe_tag},
            entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        };
        let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let mut game = open_game(&dir.0);
        let pos = BlockPos::new(8, 160, 8);
        load(&mut game, ChunkPos::of_block(pos));
        join_probe(&mut game, [8.5, 160., 5.]);
        console(&mut game, "gamerule spawn_mobs false");
        game.world
            .set_difficulty(glowberry_anvil::Difficulty::Normal);
        game.world.set_block(pos, block::SPAWNER);
        for kind in [
            "tnt,fuse:80s,Passengers:[{id:pig,NoAI:1b}]",
            "skeleton,NoAI:1b",
        ] {
            let nbt = format!(
                r#"{{id:"minecraft:mob_spawner",Delay:0s,SpawnCount:1s,SpawnData:{{custom_spawn_rules:{{}},entity:{{id:{kind},Pos:[8.5d,162d,8.5d]}}}}}}"#
            );
            game.world
                .set_block_entity(pos, BlockEntityData::from_nbt(Box::new(probe_tag(&nbt))));
            game.tick_spawners();
            let slot = game.entities.mob_slots().next().expect("spawned mob");
            if kind.starts_with("tnt") {
                let root = game.entities.root(slot);
                assert_eq!(root.pool(), crate::entity::TNT);
                assert_eq!(
                    game.entities.snapshot_tree(root).unwrap().passengers.len(),
                    1
                );
                game.tick_entities();
                assert_eq!(
                    game.entities.mob(slot).pos[1],
                    game.entities.tnt(root).bounds().max[1]
                );
            } else {
                assert!(game.entities.mob(slot).equipment("mainhand").is_empty());
            }
            game.entities.remove_where(|_, _| true);
        }
    }

    #[test]
    fn empty_stacks_still_have_to_fit_before_a_spawner_resets() {
        use crate::{
            block_entity::BlockEntityData,
            game::{
                commands::{console, probe_tag},
                entity_chunks::tests::{join_probe, load, open_game},
            },
        };
        let dir = tempfile::tempdir().unwrap();
        let mut game = open_game(dir.path());
        let pos = BlockPos::new(8, 160, 8);
        load(&mut game, ChunkPos::of_block(pos));
        join_probe(&mut game, [8.5, 160., 5.]);
        console(&mut game, "fill 4 159 4 12 159 12 grass_block");
        game.world.set_block(pos, block::SPAWNER);
        let data = probe_tag(
            "{id:\"minecraft:mob_spawner\",Delay:0s,MinSpawnDelay:1s,MaxSpawnDelay:9s,SpawnCount:3s,\
             SpawnData:{entity:{id:item,Item:{id:nothing,count:1}}}}",
        );
        game.world
            .set_block_entity(pos, BlockEntityData::from_nbt(Box::new(data)));
        for (seed, delay) in [(31, 0), (104_760, 8)] {
            game.spawning.random.reseed(seed);
            game.tick_spawners();
            let saved = game.world.ticker_nbt(pos, TickerKind::Spawner).unwrap();
            assert_eq!(saved.int("Delay"), Some(delay));
            assert!(game.entities.all_slots().next().is_none());
        }
        game.shutdown();
    }

    /// Ordinary spawners with settings of every sort, a tick at a time.
    #[test]
    fn odd_spawners_match_vanilla() {
        use crate::{
            block_entity::BlockEntityData,
            game::{
                commands::{console, probe_tag},
                entity_chunks::tests::{TestWorld, join_probe, load, open_game},
                trials::tests::canonical,
            },
        };
        let Some(path) = std::env::var_os("GLOWBERRY_SPAWNER_TRACE") else {
            return;
        };
        let trace = std::fs::read_to_string(path).unwrap();
        let only = std::env::var("GLOWBERRY_SPAWNER_CASE").unwrap_or_default();
        let dir = TestWorld(std::env::temp_dir().join(uuid::Uuid::new_v4().to_string()));
        let mut game = open_game(&dir.0);
        console(&mut game, "gamerule spawn_mobs false");
        let pos = BlockPos::new(8, 160, 8);
        for (x, z) in (-1..=1).flat_map(|x| (-1..=1).map(move |z| (x, z))) {
            load(&mut game, ChunkPos { x, z });
        }
        join_probe(&mut game, [8.5, 160., 5.]);
        console(&mut game, "fill 4 159 4 12 159 12 grass_block");
        let text = |nbt: &Compound| canonical(&Tag::compound(nbt.clone()));
        // `spawner_trials_match_vanilla` covers what is in the slots.
        let worn = |name: &str, gear: &Compound| {
            let slots: std::collections::BTreeSet<_> = gear.iter().map(|(slot, _)| slot).collect();
            // Loot has a random of its own, which nothing here seeds.
            let rolled = name.contains("loot_table");
            if rolled {
                String::new()
            } else {
                format!("{slots:?}")
            }
        };
        // Nor which slots it gives a chance to.
        let left = |name: &str, chances: &Compound| {
            let rolled = name.contains("slot_drop_chances");
            if rolled { String::new() } else { text(chances) }
        };
        // A slime looks another way at once, and the rest don't say.
        let facing = |kind: &str, yaw: f32| {
            let turns = ["slime", "magma_cube", "sulfur_cube"];
            let still = [
                "arrow",
                "armor_stand",
                "item",
                "minecart",
                "tnt",
                "experience_orb",
            ];
            let kind = kind.trim_start_matches("minecraft:");
            if turns.contains(&kind) || still.contains(&kind) {
                0.
            } else {
                yaw
            }
        };
        let (mut ticks, mut wrong) = (0, Vec::new());
        for plot in trace.split("case ").skip(1) {
            let (head, body) = plot.split_once("\nseed ").unwrap();
            let name = head.lines().next().unwrap();
            // Glowberry has none of these to spawn.
            let missing = [
                "entity:{}",
                "player",
                "dragon",
                " creaking",
                // Vanilla makes an item of nothing, which is gone at once.
                "{id:item}",
            ];
            if !name.contains(&*only) || missing.iter().any(|kind| name.contains(kind)) {
                continue;
            }
            game.world
                .set_difficulty(glowberry_anvil::Difficulty::Normal);
            game.world.set_day_time(6000);
            let mut crowd = None;
            let mut nbt = Compound::new();
            for line in head.lines().skip(1) {
                if let Some(rest) = line.strip_prefix("do crowd ") {
                    crowd = rest.split_once(' ');
                } else if let Some(rest) = line.strip_prefix("do ") {
                    console(&mut game, rest);
                } else {
                    nbt = probe_tag(line.strip_prefix("nbt ").unwrap());
                }
            }
            game.world.set_block(pos, block::SPAWNER);
            game.world.step_time_and_weather();
            game.world.settle_test_light();
            for run in body.split("\nseed ") {
                let mut lines = run.lines().peekable();
                let seed: i64 = lines.next().unwrap().parse().unwrap();
                game.entities.remove_where(|_, _| true);
                if let Some((count, kind)) = crowd {
                    for i in 0..count.parse().unwrap() {
                        let at = [8.5 + f64::from(i), 163., 8.5];
                        let still = probe_tag("{NoAI:1b,NoGravity:1b}");
                        game.summon(&format!("minecraft:{kind}"), at, still)
                            .unwrap();
                    }
                }
                let mut seen: Vec<_> = game.entities.all_slots().collect();
                game.world
                    .set_block_entity(pos, BlockEntityData::from_nbt(Box::new(nbt.clone())));
                let mut tick = 0;
                while let Some(row) = lines.next() {
                    let (next, saved) = row.strip_prefix("t ").unwrap().split_once(' ').unwrap();
                    game.spawning
                        .random
                        .reseed((seed * 64 + tick) * 104_729 + 31);
                    game.world.trace = Some(Vec::new());
                    game.tick_spawners();
                    let felt: Vec<_> = game
                        .world
                        .trace
                        .take()
                        .into_iter()
                        .flatten()
                        .filter_map(|traced| match traced {
                            crate::world::Traced::Heard(event, at) => {
                                let events =
                                    glowberry_data::StaticRegistry::get("minecraft:game_event");
                                let name = events.unwrap().entries[usize::from(event)];
                                Some(format!("event {name} {at:?}"))
                            }
                            _ => None,
                        })
                        .collect();
                    let draw = game.spawning.random.next_i32();
                    let mut want = vec![format!("draw {next}"), next_up(&probe_tag(saved))];
                    while let Some(event) = lines.next_if(|line| line.starts_with("event ")) {
                        let f = event.split(' ').collect::<Vec<_>>();
                        let at = [f[2], f[3], f[4]].map(|n| n.parse::<f64>().unwrap());
                        want.push(format!("event {} {at:?}", f[1]));
                    }
                    while let Some(mob) =
                        lines.next_if(|line| line.starts_with("mob ") || line.starts_with("rider "))
                    {
                        let f = mob.splitn(7, ' ').collect::<Vec<_>>();
                        let at = [f[2], f[3], f[4]].map(|n| n.parse::<f64>().unwrap());
                        let yaw = f[5].parse::<f32>().unwrap();
                        // Two compounds, the first of them often empty.
                        let (gear, drops) = f[6].split_at(split_tags(f[6]));
                        want.push(format!(
                            "{} {at:?} {} {} {}",
                            f[1],
                            facing(f[1], yaw),
                            worn(name, &probe_tag(gear)),
                            left(name, &probe_tag(drops.trim()))
                        ));
                    }
                    let saved = game.world.ticker_nbt(pos, TickerKind::Spawner).unwrap();
                    let mut got = vec![format!("draw {draw}"), next_up(saved)];
                    got.extend(felt);
                    let slots: Vec<_> = game.entities.all_slots().collect();
                    for slot in slots {
                        if seen.contains(&slot) {
                            continue;
                        }
                        seen.push(slot);
                        let (kind, _) = game.entities.description(slot);
                        // Vanilla seats a rider on its first turn.
                        let root = game.entities.root(slot);
                        let (_, _, at) = game.entities.identity(root);
                        let (yaw, extra) = if slot.is_mob() {
                            let mob = game.entities.mob(slot);
                            (mob.yaw, mob.extra.clone())
                        } else {
                            (0., None)
                        };
                        let data = |key: &str| extra.as_deref().and_then(|nbt| nbt.compound(key));
                        let empty = Compound::new();
                        got.push(format!(
                            "{kind} {at:?} {} {} {}",
                            facing(kind, yaw),
                            worn(name, data("equipment").unwrap_or(&empty)),
                            left(name, data("drop_chances").unwrap_or(&empty))
                        ));
                    }
                    got.sort();
                    want.sort();
                    if got != want {
                        wrong.push(format!(
                            "{name} seed {seed} tick {tick}\n  got  {}\n  want {}",
                            got.join("\n       "),
                            want.join("\n       ")
                        ));
                    }
                    ticks += 1;
                    tick += 1;
                }
            }
        }
        assert!(ticks > 0);
        let cases: std::collections::BTreeSet<_> = wrong
            .iter()
            .map(|line| line.split_inclusive(" seed ").next().unwrap())
            .collect();
        let shown = wrong
            .iter()
            .take(12)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            wrong.is_empty(),
            "{} of {ticks}: {cases:#?}\n{shown}",
            wrong.len()
        );
    }

    /// How long a spawner has to wait and what for.
    fn next_up(nbt: &Compound) -> String {
        let delay = nbt.get("Delay").map(|_| Settings::read(nbt).delay);
        let next = chosen(nbt).map(|data| {
            let id = data.compound("entity").unwrap().str("id");
            let id = id.unwrap_or("nothing").trim_start_matches("minecraft:");
            // Vanilla drops an id it can't read when it saves.
            if id.contains('!') { "nothing" } else { id }
        });
        format!("{delay:?} then {next:?}")
    }

    /// Where the first of two compounds in a line ends.
    fn split_tags(text: &str) -> usize {
        let mut depth = 0;
        for (at, c) in text.char_indices() {
            depth += i32::from(c == '{') - i32::from(c == '}');
            if depth == 0 {
                return at + 1;
            }
        }
        text.len()
    }

    #[test]
    fn saving_a_cart_preserves_the_countdown_and_random_draws() {
        use crate::{
            entity::cart::{Cart, Kind},
            game::{
                commands::probe_tag,
                entity_chunks::tests::{join_probe, load, open_game},
            },
        };
        use glowberry_features::random::CarverRandom;
        let dir = tempfile::tempdir().unwrap();
        let mut game = open_game(dir.path());
        load(&mut game, ChunkPos { x: 0, z: 0 });
        join_probe(&mut game, [8.5, -60., 8.5]);
        let pos = BlockPos::new(8, -60, 8);
        let mut cart = Cart::new(Kind::Spawner, 17, [8.5, -60., 8.5]);
        cart.id = 17;
        let slot = game.entities.add_cart(cart);
        for source in [
            "{}",
            "{Delay:5s,SpawnPotentials:[{weight:2,data:{entity:{id:pig}}},{weight:3,data:{entity:{id:cow}}}]}",
        ] {
            let raw = probe_tag(source);
            *game.entities.cart_mut(slot).data_mut() = raw.clone();
            let saved = game.entities.snapshot_data(slot).unwrap();
            let mut run = |data: Compound| {
                *game.entities.cart_mut(slot).data_mut() = data;
                game.spawning.random = CarverRandom::new(123);
                for _ in 0..4 {
                    game.tick_spawner(pos, Some(slot));
                }
                let delay = game.entities.cart(slot).data().unwrap().short("Delay");
                let next = game.restart_spawner(pos, Some(slot));
                let mob = chosen(game.entities.cart(slot).data().unwrap()).cloned();
                (delay, next, mob, game.spawning.random.below(1000000))
            };
            assert_eq!(run(raw), run(saved));
        }

        // A reset to 65536 shows zero, but the next tick still counts down.
        *game.entities.cart_mut(slot).data_mut() =
            probe_tag("{MinSpawnDelay:65536,MaxSpawnDelay:20}");
        assert_eq!(game.restart_spawner(pos, Some(slot)), 65536);
        let shown = |game: &Game| game.entities.snapshot_data(slot).unwrap().short("Delay");
        assert_eq!(shown(&game), Some(0));
        game.tick_spawner(pos, Some(slot));
        assert_eq!(shown(&game), Some(-1));
    }

    #[test]
    fn a_bare_spawner_gets_vanillas_settings_and_potentials() {
        let mut nbt = Compound::new().with(
            "SpawnData",
            Compound::new().with("entity", Compound::new().with("id", "minecraft:blaze")),
        );
        complete(&mut nbt);
        let settings = Settings::read(&nbt);
        assert_eq!(
            (
                settings.delay,
                settings.min_delay,
                settings.max_delay,
                settings.count,
                settings.max_nearby,
                settings.player_range,
                settings.spawn_range,
            ),
            (20, 200, 800, 4, 6, 16, 4)
        );
        let Some(Tag::List(potentials)) = nbt.get("SpawnPotentials") else {
            panic!("no SpawnPotentials");
        };
        assert_eq!(potentials.len(), 1);
    }

    /// Mineshafts and dungeons name cave spiders, which spawn in the dark as
    /// zombies do.
    #[test]
    fn a_mineshaft_spawner_spawns_cave_spiders() {
        use crate::{
            block_entity::BlockEntityData,
            game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        };
        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-spawner-{}", uuid::Uuid::new_v4())),
        );
        let mut game = open_game(&dir.0);
        for x in -1..=1 {
            for z in -1..=1 {
                load(&mut game, ChunkPos { x, z });
            }
        }
        game.world
            .set_difficulty(glowberry_anvil::Difficulty::Normal);
        game.world.set_day_time(18000);
        let pos = BlockPos::new(8, -55, 8);
        game.world.set_block(pos, block::SPAWNER);
        game.world.set_block_entity(
            pos,
            BlockEntityData::from_nbt(Box::new(
                Compound::new().with("id", "minecraft:mob_spawner").with(
                    "SpawnData",
                    Compound::new().with(
                        "entity",
                        Compound::new().with("id", "minecraft:cave_spider"),
                    ),
                ),
            )),
        );
        join_probe(&mut game, [8.5, -60.0, 14.5]);
        let spawned = |game: &Game| {
            game.entities
                .mob_slots()
                .any(|slot| game.entities.mob(slot).type_id.name() == "minecraft:cave_spider")
        };
        for _ in 0..50 {
            game.world
                .ticker_nbt_mut(pos, TickerKind::Spawner)
                .unwrap()
                .insert("Delay", 0_i16);
            game.tick_spawners();
            if spawned(&game) {
                break;
            }
        }
        assert!(spawned(&game));
        game.world.shutdown();
    }

    #[test]
    fn slime_spawner_respects_difficulty_and_explicit_size_in_daylight() {
        use crate::{
            block_entity::BlockEntityData,
            game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        };
        use glowberry_anvil::Difficulty;
        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-spawner-{}", uuid::Uuid::new_v4())),
        );
        let mut game = open_game(&dir.0);
        let pos = BlockPos::new(8, 64, 8);
        load(&mut game, ChunkPos::of_block(pos));
        let entity = Compound::new()
            .with("id", "minecraft:slime")
            .with("Size", 1)
            .with("Pos", [4.5, 64.0, 8.5].map(Tag::Double).to_vec());
        let nbt = Compound::new()
            .with("id", "minecraft:mob_spawner")
            .with("Delay", 0_i16)
            .with("SpawnCount", 1_i16)
            .with("SpawnData", Compound::new().with("entity", entity));
        game.world.set_block(pos, block::SPAWNER);
        game.world
            .set_block_entity(pos, BlockEntityData::from_nbt(Box::new(nbt)));
        game.world.set_day_time(6000);
        join_probe(&mut game, [8.5, 64.0, 14.5]);
        game.world.set_difficulty(Difficulty::Peaceful);
        game.tick_spawners();
        assert_eq!(game.entities.mob_slots().count(), 0);
        game.world.set_difficulty(Difficulty::Normal);
        game.tick_spawners();
        let slot = game
            .entities
            .mob_slots()
            .next()
            .expect("slime from spawner");
        let mob = game.entities.mob(slot);
        assert_eq!(mob.type_id.name(), "minecraft:slime");
        assert_eq!(mob.health, 4.0);
        game.world.shutdown();
    }

    #[test]
    fn light_limits_read_arrays_and_wrap_long_values() {
        for range in ["[I;0,7]", "[B;0b,7b]", "[L;0L,7L]"] {
            let data = crate::game::commands::probe_tag(&format!(
                "{{custom_spawn_rules:{{block_light_limit:{range},sky_light_limit:4294967297L}}}}"
            ));
            assert_eq!(light_rules(&data), Some(((0, 7), (1, 1))));
        }
    }

    #[test]
    fn settings_read_any_integer_width() {
        let nbt = Compound::new()
            .with("Delay", Tag::Short(7))
            .with("SpawnCount", Tag::Byte(2))
            .with("RequiredPlayerRange", Tag::Int(40));
        let settings = Settings::read(&nbt);
        assert_eq!(
            (settings.delay, settings.count, settings.player_range),
            (7, 2, 40)
        );
    }

    /// An inactive spawner keeps its chunk clean, while an active countdown
    /// or restart marks it dirty and persists across a clean shutdown.
    #[test]
    fn spawner_countdown_persists_across_reopen_while_inactive_stays_clean() {
        use crate::{
            block_entity::BlockEntityData,
            game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        };
        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-spawner-save-{}", uuid::Uuid::new_v4())),
        );
        let pos = BlockPos::new(8, -55, 8);
        let origin = ChunkPos { x: 0, z: 0 };

        let mut setup = open_game(&dir.0);
        load(&mut setup, origin);
        setup.world.set_block(pos, block::SPAWNER);
        let mut nbt = Compound::new()
            .with("id", "minecraft:mob_spawner")
            .with("x", pos.x)
            .with("y", pos.y)
            .with("z", pos.z)
            .with("Delay", 100_i16)
            .with(
                "SpawnData",
                Compound::new().with("entity", Compound::new().with("id", "minecraft:zombie")),
            );
        complete(&mut nbt);
        setup
            .world
            .set_block_entity(pos, BlockEntityData::from_nbt(Box::new(nbt)));
        setup.shutdown();

        // Reopen with no player nearby: ticking leaves the chunk clean.
        let mut game = open_game(&dir.0);
        load(&mut game, origin);
        assert_eq!(
            Settings::read(game.world.ticker_nbt(pos, TickerKind::Spawner).unwrap()).delay,
            100
        );
        game.tick_spawners();
        assert!(
            !game
                .world
                .loaded(origin)
                .unwrap()
                .is_unsaved(game.world.game_time())
        );

        // A player out of range also leaves the chunk clean.
        join_probe(&mut game, [80.5, -60.0, 80.5]);
        game.tick_spawners();
        assert!(
            !game
                .world
                .loaded(origin)
                .unwrap()
                .is_unsaved(game.world.game_time())
        );

        // Move the player within range and count down five ticks.
        game.players[0].position = [8.5, -60.0, 12.5];
        for _ in 0..5 {
            game.tick_spawners();
        }
        assert!(
            game.world
                .loaded(origin)
                .unwrap()
                .is_unsaved(game.world.game_time())
        );
        assert_eq!(
            Settings::read(game.world.ticker_nbt(pos, TickerKind::Spawner).unwrap()).delay,
            95
        );
        game.shutdown();

        // Reopen and confirm the decremented delay reached disk.
        let mut reopened = open_game(&dir.0);
        load(&mut reopened, origin);
        assert_eq!(
            Settings::read(reopened.world.ticker_nbt(pos, TickerKind::Spawner).unwrap()).delay,
            95
        );
        reopened.shutdown();
    }

    #[test]
    fn animal_spawner_light_matches_vanilla() {
        use crate::{
            block_entity::BlockEntityData,
            game::entity_chunks::tests::{TestWorld, join_probe, load, open_game},
        };
        let Some(path) = std::env::var_os("GLOWBERRY_ANIMAL_LIGHT_TRACE") else {
            return;
        };
        let trace = std::fs::read_to_string(path).unwrap();
        let dir = TestWorld(
            std::env::temp_dir().join(format!("glowberry-animal-spawner-{}", uuid::Uuid::new_v4())),
        );
        let mut game = open_game(&dir.0);
        for cx in -1..=1 {
            for cz in -1..=1 {
                load(&mut game, ChunkPos { x: cx, z: cz });
            }
        }
        game.world
            .set_difficulty(glowberry_anvil::Difficulty::Normal);
        join_probe(&mut game, [8.5, 160., 5.]);
        let pos = BlockPos::new(8, 160, 8);
        let target = BlockPos::new(10, 160, 8);
        game.world.set_block(pos, block::SPAWNER);
        let mut prev_sky = None;
        let mut prev_block = None;
        let mut cases = 0;
        for row in trace
            .lines()
            .filter_map(|line| line.strip_prefix("spawner "))
        {
            let [animal, floor, time, sky, block_light, darken, expected] = row
                .split_whitespace()
                .collect::<Vec<_>>()
                .try_into()
                .unwrap();
            let sky: u8 = sky.parse().unwrap();
            let block_light: u8 = block_light.parse().unwrap();
            let darken: u8 = darken.parse().unwrap();
            let expected: usize = expected.parse().unwrap();
            game.world
                .set_day_time(if time == "night" { 18000 } else { 6000 });
            game.world.step_time_and_weather();
            assert_eq!(game.world.sky_darken(), darken, "{row}");
            if prev_sky != Some(sky) {
                let leaf_y = if sky == 15 {
                    -1
                } else {
                    target.y + 14 - i32::from(sky)
                };
                for y in [target.y + 5, target.y + 6, target.y + 14] {
                    let state = if y == leaf_y {
                        block::OAK_LEAVES
                    } else {
                        block::AIR
                    };
                    for x in -8..=28 {
                        for z in -8..=28 {
                            game.world.set_block(BlockPos::new(x, y, z), state);
                        }
                    }
                }
                prev_sky = Some(sky);
            }
            if prev_block != Some(block_light) {
                let at_target = if block_light == 15 {
                    block::LIGHT.with_str("level", "15").unwrap()
                } else {
                    block::AIR
                };
                let above = if block_light == 8 || block_light == 9 {
                    block::LIGHT
                        .with_str("level", &(block_light + 2).to_string())
                        .unwrap()
                } else {
                    block::AIR
                };
                game.world.set_block(target, at_target);
                game.world
                    .set_block(BlockPos::new(target.x, target.y + 2, target.z), above);
                prev_block = Some(block_light);
            }
            let floor_state = glowberry_data::BlockId::from_name(floor)
                .unwrap()
                .default_state();
            game.world
                .set_block(BlockPos::new(target.x, target.y - 1, target.z), floor_state);
            game.world.settle_test_light();
            assert_eq!(game.world.sky_light(target), sky, "{row}");
            assert_eq!(game.world.block_light(target), block_light, "{row}");
            let nbt = Compound::new()
                .with("id", "minecraft:mob_spawner")
                .with("Delay", 0_i16)
                .with("SpawnCount", 1_i16)
                .with("MaxNearbyEntities", 1_i16)
                .with("MinSpawnDelay", 3_i16)
                .with("MaxSpawnDelay", 3_i16)
                .with(
                    "SpawnData",
                    Compound::new().with(
                        "entity",
                        Compound::new().with("id", animal).with(
                            "Pos",
                            vec![Tag::Double(10.5), Tag::Double(160.0), Tag::Double(8.5)],
                        ),
                    ),
                );
            game.world
                .set_block_entity(pos, BlockEntityData::from_nbt(Box::new(nbt)));
            game.tick_spawners();
            let actual = game
                .entities
                .mob_slots()
                .map(|slot| game.entities.mob(slot))
                .filter(|mob| mob.pos == [10.5, 160.0, 8.5])
                .count();
            assert_eq!(actual, expected, "{row}");
            game.entities.remove_where(|_, slot| slot.is_mob());
            cases += 1;
        }
        assert!(cases > 0);
        game.world.shutdown();
    }
}
