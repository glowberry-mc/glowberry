//! Block and cart spawners count down and place mobs while a player is
//! nearby. The saved NBT holds both the timer and the next mob.

use glowberry_data::{Aabb, EntityTypeId, block};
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
    spawning::{current_shade, monster_light, monster_light_rule},
};
use crate::game::tables::Stage;
use crate::{
    block::Effect,
    block_entity::TickerKind,
    entity::{
        intersects,
        mob::{NaturalSpawn, RegisteredMob},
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
            _ => i32::from(default),
        });
        Self {
            delay,
            min_delay,
            max_delay,
            count,
            max_nearby,
            player_range,
            spawn_range,
        }
    }
}

/// Whether [`complete`] would add any missing keys to `nbt`.
fn needs_complete(nbt: &Compound) -> bool {
    DEFAULTS.iter().any(|(key, _)| !nbt.contains(key))
        || (!nbt.contains("SpawnPotentials") && nbt.contains("SpawnData"))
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
fn complete(nbt: &mut Compound) {
    spawner_defaults(nbt);
    if !nbt.contains("SpawnPotentials")
        && let Some(data) = nbt.get("SpawnData").cloned()
    {
        nbt.insert(
            "SpawnPotentials",
            vec![Tag::compound(
                Compound::new().with("data", data).with("weight", 1),
            )],
        );
    }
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
                nbt.insert("Delay", (delay - 1) as i16);
            }
            return;
        }

        let data = self
            .spawner_data(pos, cart)
            .and_then(|nbt| nbt.compound("SpawnData"))
            .cloned();
        let Some(data) = data else {
            self.restart_spawner(pos, cart);
            return;
        };
        let mut spawned = false;
        for _ in 0..settings.count.max(0) {
            match self.spawner_attempt(pos, &settings, &data) {
                Attempt::Spawned => spawned = true,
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

    /// One try at placing a mob. Where it goes is drawn around the spawner
    /// unless the mob's data names a spot.
    fn spawner_attempt(&mut self, pos: BlockPos, settings: &Settings, data: &Compound) -> Attempt {
        let Some(entity) = data.compound("entity") else {
            return Attempt::Crowded;
        };
        let Some(type_id) = entity.str("id").and_then(EntityTypeId::from_name) else {
            return Attempt::Crowded;
        };
        let Some(ty) = self.world.mob_registry().get(type_id) else {
            return Attempt::Crowded;
        };
        let spread = f64::from(settings.spawn_range);
        let at = self.spawner_point(pos, spread, entity);
        let (width, height) = ty.dimensions();
        let radius = f64::from(width) * 0.5;
        let area = Aabb {
            min: [at[0] - radius, at[1], at[2] - radius],
            max: [at[0] + radius, at[1] + f64::from(height), at[2] + radius],
        };
        if physics::is_stuck(&self.world, &area)
            || !self.spawner_allows(ty, at, data.compound("custom_spawn_rules"))
        {
            return Attempt::Blocked;
        }

        let near = Aabb {
            min: [pos.x, pos.y, pos.z].map(|axis| f64::from(axis) - spread),
            max: [pos.x, pos.y, pos.z].map(|axis| f64::from(axis) + 1.0 + spread),
        };
        let mut nearby = 0;
        self.entities.visit_sections(&near, |slot| {
            if slot.is_mob() {
                let mob = self.entities.mob(slot);
                nearby += i32::from(mob.type_id == type_id && intersects(&near, &mob.bbox()));
            }
        });
        if nearby >= settings.max_nearby {
            return Attempt::Crowded;
        }

        let slot = match self.spawner_mob(ty, at, entity, data) {
            Ok(slot) => slot,
            Err(refused) => return refused,
        };
        let id = self.entities.mob(slot).id;
        self.apply_effects([Effect::Event {
            except: None,
            event: LevelEvent {
                event: SPAWN_PARTICLES,
                pos,
                data: 0,
                global: false,
            },
        }]);
        self.broadcast_entity(
            id,
            encode(&play::EntityEvent {
                entity_id: id,
                event: SPAWN_POOF,
            }),
        );
        Attempt::Spawned
    }

    /// Where a spawner tries next: a spot drawn around the block, unless the
    /// mob's data names one.
    pub(super) fn spawner_point(
        &mut self,
        pos: BlockPos,
        spread: f64,
        entity: &Compound,
    ) -> [f64; 3] {
        let named = entity.list("Pos").and_then(|list| match list {
            [x, y, z] => Some([x.as_double()?, y.as_double()?, z.as_double()?]),
            _ => None,
        });
        named.unwrap_or_else(|| {
            let x = f64::from(pos.x)
                + (self.spawning.random.next_f64() - self.spawning.random.next_f64()) * spread
                + 0.5;
            let y = f64::from(pos.y + self.spawning.random.below(3) - 1);
            let z = f64::from(pos.z)
                + (self.spawning.random.next_f64() - self.spawning.random.next_f64()) * spread
                + 0.5;
            [x, y, z]
        })
    }

    /// Places the mob a spawner's `data` describes and dresses it from the
    /// equipment table, if the data names one.
    pub(super) fn spawner_mob(
        &mut self,
        ty: RegisteredMob,
        at: [f64; 3],
        entity: &Compound,
        data: &Compound,
    ) -> Result<crate::entity::Slot, Attempt> {
        let yaw = self.spawning.random.next_f32() * 360.0;
        let mut entity = entity.clone();
        // Riders each face their own way.
        turn_riders(&mut entity, &mut || self.spawning.random.next_f32() * 360.0);
        let area = ty.initial_box(at);
        if super::spawning::mob_obstructs(&self.entities, &area)
            || self.players.iter().any(|player| {
                player.game_mode != GameMode::Spectator
                    && !player.vitals.is_dead()
                    && intersects(&area, &player.hitbox())
            })
        {
            return Err(Attempt::Blocked);
        }
        let slot = if entity.len() == 1 {
            self.spawn_from_spawner(ty, at, yaw)
        } else {
            entity.insert("Rotation", vec![Tag::Float(yaw), Tag::Float(0.0)]);
            let Ok(slot) = self.summon(ty.id().name(), at, entity) else {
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

    /// Whether the mob may appear at `at` for a spawner: no hostile mobs on
    /// peaceful, and monsters that mind the light need it dark enough. The
    /// general ground check is skipped, but species such as bats still
    /// require a particular floor.
    pub(super) fn spawner_allows(
        &mut self,
        ty: RegisteredMob,
        at: [f64; 3],
        rules: Option<&Compound>,
    ) -> bool {
        if ty.despawns_on_peaceful()
            && self.world.difficulty() == glowberry_anvil::Difficulty::Peaceful
        {
            return false;
        }
        let pos = BlockPos::new(
            at[0].floor() as i32,
            at[1].floor() as i32,
            at[2].floor() as i32,
        );
        if let Some(rules) = rules {
            let Some(chunk) = self.world.loaded(ChunkPos::of_block(pos)) else {
                return false;
            };
            let accepts = |key, channel| {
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
                if let Some(limit) = rules.int(key) {
                    return level == limit;
                }
                rules.compound(key).is_none_or(|range| {
                    let min = range.int("min_inclusive").unwrap_or(0);
                    let max = range.int("max_inclusive").unwrap_or(15);
                    (min..=max).contains(&level)
                })
            };
            return accepts("block_light_limit", Channel::Block)
                && accepts("sky_light_limit", Channel::Sky);
        }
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
            _ if ty.hooks().dark_spawner => {}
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
        monster_light(
            level(Channel::Sky),
            || level(Channel::Block),
            shade,
            &mut self.spawning.random,
            rule,
        )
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
            settings.min_delay
                + self
                    .spawning
                    .random
                    .below(settings.max_delay - settings.min_delay)
        };
        nbt.insert("Delay", delay as i16);
        let potentials = nbt.list("SpawnPotentials").unwrap_or_default();
        let mut weights = potentials.iter().map(|entry| {
            entry
                .as_compound()
                .and_then(|entry| entry.int("weight"))
                .unwrap_or(1)
                .max(0)
        });
        // Keep the current spawn data if the list has no valid draw.
        if let Some(total) = weights.clone().try_fold(0, i32::checked_add)
            && total > 0
        {
            let mut roll = self.spawning.random.below(total);
            if let Some(chosen) = weights.position(|weight| {
                roll -= weight;
                roll < 0
            }) && let Some(data) = potentials[chosen]
                .as_compound()
                .and_then(|entry| entry.get("data"))
                .cloned()
            {
                nbt.insert("SpawnData", data);
            }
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
