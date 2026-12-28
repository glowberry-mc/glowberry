//! Trial spawners. The saved block entity is the whole state, so a spawner
//! with nobody near costs one look at its block state each tick and a scan
//! once a second.

use std::sync::Arc;

use glowberry_data::{
    BlockState, EntityTypeId,
    property::{OMINOUS, TRIAL_SPAWNER_STATE, TrialPhase},
};
use glowberry_features::random::CarverRandom;
use glowberry_nbt::{Compound, Limits, Tag};
use glowberry_protocol::{
    item::ItemStack,
    packets::{
        block::{BlockPos, LevelEvent, Sound},
        play::GameMode,
    },
};

use super::{Game, effects::Living, ray::Ray, redstone::ejection};
use crate::game::tables::Stage;
use crate::{
    block::flags,
    block_entity::TickerKind,
    effects::{Effect, EffectId},
    entity::{Slot, ominous::OminousItem, physics, saved::uuid_words},
};

/// Players are looked for on one tick in twenty, staggered by position.
const SCAN_INTERVAL: i64 = 20;
const FIRST_MOB_DELAY: i64 = 40;
const OPENING_DELAY: i64 = 40;
const REWARD_INTERVAL: i64 = 30;
const ITEM_INTERVAL: i64 = 160;
/// Bad Omen turns into this much Trial Omen per level.
const OMEN_TICKS: i32 = 18_000;
/// A mob further than this many blocks from its spawner is let go.
const LEASH: i64 = 47;
/// One set of ominous items covers this many blocks on each axis.
const ITEM_CELL: [i32; 3] = [30, 20, 30];

/// Rewards stray a third as far as a dispenser's throws.
const EJECT_SPREAD: f64 = 0.034455;

const SPAWNED: i32 = 3011;
const MOB_APPEARED: i32 = 3012;
const PLAYER_FOUND: i32 = 3013;
const EJECTED: i32 = 3014;
/// How close a player has to be when the block doesn't say.
const REQUIRED_RANGE: i32 = 14;
const PLAYER_FOUND_OMINOUS: i32 = 3019;
const OMINOUS_FOUND: i32 = 3020;

/// One of a spawner's two configurations.
#[derive(Debug)]
struct Config {
    range: f64,
    /// Mobs in the whole trial and at any one time, each with what every
    /// player after the first adds.
    total: [f32; 2],
    at_once: [f32; 2],
    interval: i64,
    mobs: Vec<(i32, Compound)>,
    rewards: Vec<(i32, Box<str>)>,
    ominous_items: Box<str>,
}

/// The shipped configurations read so far.
#[derive(Default)]
pub(super) struct Configs(Vec<(Box<str>, Arc<Config>)>);

/// Weighted entries as vanilla writes them, `{data, weight}`.
fn weighted<T>(
    nbt: &Compound,
    key: &str,
    read: impl Fn(&Tag) -> Option<T>,
) -> Option<Vec<(i32, T)>> {
    nbt.list(key).map(|entries| {
        entries
            .iter()
            .filter_map(Tag::as_compound)
            .filter_map(|entry| {
                Some((
                    entry.int("weight").unwrap_or(1).max(0),
                    read(entry.get("data")?)?,
                ))
            })
            .collect()
    })
}

impl Config {
    fn read(nbt: &Compound) -> Self {
        let number = |key, default| nbt.float(key).unwrap_or(default);
        let table = |tag: &Tag| tag.as_str().map(Box::from);
        Self {
            range: f64::from(nbt.int("spawn_range").unwrap_or(4)),
            total: [
                number("total_mobs", 6.),
                number("total_mobs_added_per_player", 2.),
            ],
            at_once: [
                number("simultaneous_mobs", 2.),
                number("simultaneous_mobs_added_per_player", 1.),
            ],
            interval: i64::from(nbt.int("ticks_between_spawn").unwrap_or(40)),
            mobs: weighted(nbt, "spawn_potentials", |data| data.as_compound().cloned())
                .unwrap_or_default(),
            rewards: weighted(nbt, "loot_tables_to_eject", table).unwrap_or_else(|| {
                vec![
                    (1, "minecraft:spawners/trial_chamber/consumables".into()),
                    (1, "minecraft:spawners/trial_chamber/key".into()),
                ]
            }),
            ominous_items: nbt
                .str("items_to_drop_when_ominous")
                .unwrap_or("minecraft:spawners/trial_chamber/items_to_drop_when_ominous")
                .into(),
        }
    }
}

/// A configuration from the jar's data. An unknown one falls back to the defaults.
fn shipped(id: &str) -> Compound {
    glowberry_data::trial_spawner(id)
        .and_then(|mut bytes| {
            glowberry_nbt::read_network_slice(&mut bytes, Limits::unlimited()).ok()
        })
        .and_then(Tag::into_compound)
        .unwrap_or_default()
}

fn scaled([base, added]: [f32; 2], players: usize) -> i32 {
    (base + added * players.saturating_sub(1) as f32).floor() as i32
}

/// The index drawn from `weights`, or nothing without a draw if they sum to zero.
fn pick(random: &mut CarverRandom, weights: impl Iterator<Item = i32> + Clone) -> Option<usize> {
    let total = weights.clone().try_fold(0i32, i32::checked_add)?;
    if total <= 0 {
        return None;
    }
    let mut roll = random.below(total);
    let mut weights = weights;
    weights.position(|weight| {
        roll -= weight;
        roll < 0
    })
}

pub(super) fn ids(nbt: &Compound, key: &str) -> Vec<u128> {
    nbt.list(key)
        .unwrap_or_default()
        .iter()
        .filter_map(|id| match id.as_int_array()? {
            &[a, b, c, d] => Some(
                [a, b, c, d]
                    .iter()
                    .fold(0, |id, &word| id << 32 | u128::from(word as u32)),
            ),
            _ => None,
        })
        .collect()
}

pub(super) fn set_ids(nbt: &mut Compound, key: &str, ids: &[u128]) {
    if ids.is_empty() {
        nbt.remove(key);
    } else {
        nbt.insert(
            key,
            ids.iter()
                .map(|&id| Tag::int_array(uuid_words(id)))
                .collect::<Vec<_>>(),
        );
    }
}

/// Forgets how far a trial got but keeps its players and the block's settings.
fn restart(nbt: &mut Compound) {
    for key in [
        "current_mobs",
        "cooldown_ends_at",
        "next_mob_spawns_at",
        "total_mobs_spawned",
        "spawn_data",
        "ejecting_loot_table",
    ] {
        nbt.remove(key);
    }
}

fn names_a_mob(data: &Compound) -> bool {
    data.compound("entity")
        .is_some_and(|entity| entity.contains("id"))
}

fn centre(pos: BlockPos) -> [f64; 3] {
    [pos.x, pos.y, pos.z].map(|axis| f64::from(axis) + 0.5)
}

pub(super) fn block_of(at: [f64; 3]) -> BlockPos {
    let [x, y, z] = at.map(|axis| axis.floor() as i32);
    BlockPos::new(x, y, z)
}

pub(super) fn distance_squared(a: BlockPos, b: BlockPos) -> i64 {
    [a.x - b.x, a.y - b.y, a.z - b.z]
        .iter()
        .map(|&d| i64::from(d) * i64::from(d))
        .sum()
}

impl Game {
    fn trial_config(&mut self, pos: BlockPos, ominous: bool) -> Option<Arc<Config>> {
        let key = if ominous {
            "ominous_config"
        } else {
            "normal_config"
        };
        let id = match self
            .world
            .ticker_nbt(pos, TickerKind::TrialSpawner)?
            .get(key)
        {
            Some(Tag::String(id)) => id,
            Some(Tag::Compound(inline)) => return Some(Arc::new(Config::read(inline))),
            _ => return Some(Arc::new(Config::read(&Compound::new()))),
        };
        if let Some((_, config)) = self.trials.0.iter().find(|(known, _)| known == id) {
            return Some(config.clone());
        }
        let config = Arc::new(Config::read(&shipped(id)));
        self.trials.0.push((id.clone(), config.clone()));
        Some(config)
    }

    /// A spawn egg makes both configurations spawn one kind of mob and
    /// starts the block afresh.
    pub(super) fn change_trial_spawner(&mut self, pos: BlockPos, kind: EntityTypeId) -> bool {
        let state = self.world.block(pos);
        let Some(ominous) = state.get(OMINOUS) else {
            return false;
        };
        let Some(nbt) = self.world.ticker_nbt_mut(pos, TickerKind::TrialSpawner) else {
            return false;
        };
        let entity = Compound::new().with("id", kind.name());
        let mob = Compound::new()
            .with("data", Compound::new().with("entity", entity))
            .with("weight", 1);
        for key in ["normal_config", "ominous_config"] {
            let mut config = match nbt.get(key) {
                Some(Tag::String(id)) => shipped(id),
                Some(Tag::Compound(inline)) => (**inline).clone(),
                _ => Compound::new(),
            };
            config.insert("spawn_potentials", vec![Tag::compound(mob.clone())]);
            nbt.insert(key, config);
        }
        restart(nbt);
        nbt.remove("registered_players");
        self.set_trial(pos, state, TrialPhase::WaitingForPlayers, ominous);
        let mut level = blocks!(self);
        let state = level.block(pos);
        level.emit_game_event(pos, glowberry_data::game_event::BLOCK_CHANGE, state);
        true
    }

    pub(super) fn tick_trial_spawner(&mut self, pos: BlockPos) {
        let state = self.world.block(pos);
        let (Some(phase), Some(ominous)) = (state.get(TRIAL_SPAWNER_STATE), state.get(OMINOUS))
        else {
            return;
        };
        let now = self.world.game_time();
        match phase {
            TrialPhase::Inactive | TrialPhase::WaitingForPlayers => {
                if !self.has_trial_mob(pos, ominous) {
                    if phase != TrialPhase::Inactive && self.trials_allowed() {
                        self.set_trial(pos, state, TrialPhase::Inactive, ominous);
                    }
                } else if phase == TrialPhase::Inactive {
                    self.set_trial(pos, state, TrialPhase::WaitingForPlayers, ominous);
                } else {
                    self.scan_for_challengers(pos, state, phase, ominous, now);
                }
            }
            TrialPhase::Active => self.run_trial(pos, state, ominous, now),
            TrialPhase::WaitingForRewardEjection => {
                if i128::from(now) >= self.trial_reward_time(pos) + i128::from(OPENING_DELAY) {
                    self.power_sound(pos, "minecraft:block.trial_spawner.open_shutter");
                    self.set_trial(pos, state, TrialPhase::EjectingReward, ominous);
                }
            }
            TrialPhase::EjectingReward => self.eject_trial_reward(pos, state, ominous, now),
            TrialPhase::Cooldown => {
                if self.scan_for_challengers(pos, state, phase, ominous, now) {
                    return;
                }
                let ends = self
                    .world
                    .ticker_nbt(pos, TickerKind::TrialSpawner)
                    .and_then(|nbt| nbt.long("cooldown_ends_at"));
                if now >= ends.unwrap_or(0) {
                    if let Some(nbt) = self.world.ticker_nbt_mut(pos, TickerKind::TrialSpawner) {
                        restart(nbt);
                        nbt.remove("registered_players");
                    }
                    self.set_trial(pos, state, TrialPhase::WaitingForPlayers, false);
                }
            }
        }
    }

    fn set_trial(&mut self, pos: BlockPos, state: BlockState, phase: TrialPhase, ominous: bool) {
        let state = state
            .with(TRIAL_SPAWNER_STATE, phase)
            .and_then(|state| state.with(OMINOUS, ominous))
            .expect("a trial spawner state");
        self.set_ticker_block(pos, state);
    }

    /// Changes a spawner's or vault's block and sends its data along with it.
    pub(super) fn set_ticker_block(&mut self, pos: BlockPos, state: BlockState) {
        let mut level = blocks!(self);
        level.set_block(pos, state, flags::DEFAULT);
        let effects = level.effects;
        self.apply_effects(effects);
        self.changes.record(pos, true);
    }

    /// Draws the next mob, or answers false if the configuration has none.
    fn pick_trial_mob(&mut self, pos: BlockPos, ominous: bool) -> bool {
        let Some(config) = self.trial_config(pos, ominous) else {
            return false;
        };
        let data = pick(
            &mut self.spawning.random,
            config.mobs.iter().map(|(weight, _)| *weight),
        )
        .map_or_else(
            || Compound::new().with("entity", Compound::new()),
            |chosen| config.mobs[chosen].1.clone(),
        );
        let known = names_a_mob(&data);
        if let Some(nbt) = self.world.ticker_nbt_mut(pos, TickerKind::TrialSpawner) {
            nbt.insert("spawn_data", data);
        }
        self.changes.record(pos, true);
        known
    }

    /// Whether the spawner knows its next mob, drawing one if it hasn't yet.
    fn has_trial_mob(&mut self, pos: BlockPos, ominous: bool) -> bool {
        match self
            .world
            .ticker_nbt(pos, TickerKind::TrialSpawner)
            .and_then(|nbt| nbt.compound("spawn_data"))
        {
            Some(data) => names_a_mob(data),
            None => self.pick_trial_mob(pos, ominous),
        }
    }

    /// The survival and adventure players a trial spawner can see.
    fn challengers(&self, pos: BlockPos, range: i32) -> Vec<usize> {
        let range = i64::from(range);
        (0..self.players.len())
            .filter(|&index| {
                let player = &self.players[index];
                matches!(player.game_mode, GameMode::Survival | GameMode::Adventure)
                    && distance_squared(pos, block_of(player.position)) < range * range
                    && Ray::between(player.actor().eye_position(), centre(pos))
                        .sees_block(&self.world, pos)
            })
            .collect()
    }

    fn trials_allowed(&self) -> bool {
        let rules = self.world.game_rules();
        self.world.difficulty() != glowberry_anvil::Difficulty::Peaceful
            && rules.get_bool("minecraft:spawner_blocks_work", true)
            && rules.get_bool("minecraft:spawn_mobs", true)
    }

    /// Registers the players in sight and starts, scales up or turns ominous.
    /// Answers whether the trial turned ominous.
    fn scan_for_challengers(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        phase: TrialPhase,
        ominous: bool,
        now: i64,
    ) -> bool {
        if (pos.packed().wrapping_add(now)) % SCAN_INTERVAL != 0 || !self.trials_allowed() {
            return false;
        }
        let Some(range) = self
            .world
            .ticker_nbt(pos, TickerKind::TrialSpawner)
            .map(|nbt| nbt.int("required_player_range").unwrap_or(REQUIRED_RANGE))
        else {
            return false;
        };
        let found = self.challengers(pos, range);
        let turned = !ominous
            && self
                .take_omen(&found)
                .map(|index| self.turn_ominous(pos, phase, index, now))
                .is_some();
        if phase == TrialPhase::Cooldown && !turned {
            return false;
        }
        let nbt = self
            .world
            .ticker_nbt(pos, TickerKind::TrialSpawner)
            .expect("a loaded trial spawner");
        let mut players = ids(nbt, "registered_players");
        let before = players.len();
        for &index in &found {
            let id = self.players[index].uuid.as_u128();
            if !players.contains(&id) {
                players.push(id);
            }
        }
        if turned || players.len() > before {
            let nbt = self
                .world
                .ticker_nbt_mut(pos, TickerKind::TrialSpawner)
                .expect("a loaded trial spawner");
            set_ids(nbt, "registered_players", &players);
            if phase != TrialPhase::Cooldown && players.len() > before {
                let next = nbt
                    .long("next_mob_spawns_at")
                    .unwrap_or(0)
                    .max(now.saturating_add(FIRST_MOB_DELAY));
                nbt.insert("next_mob_spawns_at", next);
            }
            if !turned {
                let event = if ominous {
                    PLAYER_FOUND_OMINOUS
                } else {
                    PLAYER_FOUND
                };
                self.trial_event(event, pos, players.len() as i32);
            }
            if phase != TrialPhase::Active || turned {
                self.set_trial(pos, state, TrialPhase::Active, ominous || turned);
            }
        }
        turned
    }

    /// The player whose omen turns the trial. Anyone with Trial Omen comes
    /// first, then the last with Bad Omen, which becomes Trial Omen here.
    fn take_omen(&mut self, found: &[usize]) -> Option<usize> {
        let level = |index: &usize, effect| self.players[*index].effects.level(effect);
        if let Some(index) = found
            .iter()
            .find(|index| level(index, "minecraft:trial_omen") > 0)
        {
            return Some(*index);
        }
        let index = *found
            .iter()
            .rfind(|index| level(index, "minecraft:bad_omen") > 0)?;
        let ticks = OMEN_TICKS * i32::from(level(&index, "minecraft:bad_omen"));
        let target = Living::Player(index);
        self.clear_effects(target, EffectId::named("minecraft:bad_omen"));
        self.add_effect(target, Effect::omen("minecraft:trial_omen", ticks, 0));
        Some(index)
    }

    fn turn_ominous(&mut self, pos: BlockPos, phase: TrialPhase, index: usize, now: i64) {
        let interval = self
            .trial_config(pos, true)
            .map_or(0, |config| config.interval);
        let eye = block_of(self.players[index].actor().eye_position());
        self.trial_event(OMINOUS_FOUND, eye, 0);
        self.trial_event(OMINOUS_FOUND, pos, 1);
        let nbt = self
            .world
            .ticker_nbt_mut(pos, TickerKind::TrialSpawner)
            .expect("a loaded trial spawner");
        let mobs = ids(nbt, "current_mobs");
        restart(nbt);
        nbt.insert("cooldown_ends_at", now.saturating_add(ITEM_INTERVAL));
        // A trial that turns during its cooldown starts at once.
        let next = if phase == TrialPhase::Cooldown {
            0
        } else {
            now.saturating_add(interval)
        };
        nbt.insert("next_mob_spawns_at", next);
        for &mob in &mobs {
            if let Some(slot) = self.entities.find_mob_by_uuid(mob) {
                let at = block_of(self.entities.mob(slot).pos);
                self.trial_event(MOB_APPEARED, at, 0);
            }
        }
        if !mobs.is_empty() {
            let gone = self.entities.remove_where(|entities, slot| {
                slot.is_mob() && mobs.contains(&entities.mob(slot).uuid.as_u128())
            });
            self.untrack_entities(&gone);
        }
    }

    pub(super) fn trial_event(&mut self, event: i32, pos: BlockPos, data: i32) {
        self.apply_effects([crate::block::Effect::Event {
            except: None,
            event: LevelEvent {
                event,
                pos,
                data,
                global: false,
            },
        }]);
    }

    fn run_trial(&mut self, pos: BlockPos, state: BlockState, ominous: bool, now: i64) {
        let Some(config) = self.trial_config(pos, ominous) else {
            return;
        };
        self.forget_lost_mobs(pos, config.interval, now);
        if !self.trials_allowed() {
            // Peaceful or a game rule calls it off, but the mobs stay known.
            if let Some(nbt) = self.world.ticker_nbt_mut(pos, TickerKind::TrialSpawner) {
                let mobs = ids(nbt, "current_mobs");
                let data = nbt.remove("spawn_data");
                restart(nbt);
                nbt.remove("registered_players");
                set_ids(nbt, "current_mobs", &mobs);
                if let Some(data) = data {
                    nbt.insert("spawn_data", data);
                }
            }
            self.set_trial(pos, state, TrialPhase::WaitingForPlayers, ominous);
            return;
        }
        if self.scan_for_challengers(pos, state, TrialPhase::Active, ominous, now) {
            // Turning takes the rest of the tick, though the items still roll.
            if let Some(config) = self.trial_config(pos, true) {
                self.drop_ominous_item(pos, &config, now);
            }
            return;
        }
        if !self.has_trial_mob(pos, ominous) {
            self.set_trial(pos, state, TrialPhase::Inactive, ominous);
            return;
        }
        if ominous {
            self.drop_ominous_item(pos, &config, now);
        }
        let Some(nbt) = self.world.ticker_nbt(pos, TickerKind::TrialSpawner) else {
            return;
        };
        let alive = nbt.list("current_mobs").map_or(0, <[Tag]>::len) as i32;
        let spawned = nbt.int("total_mobs_spawned").unwrap_or(0);
        let players = nbt.list("registered_players").map_or(0, <[Tag]>::len);
        if spawned >= scaled(config.total, players) {
            if alive == 0 {
                let cooldown = i64::from(nbt.int("target_cooldown_length").unwrap_or(36_000));
                let nbt = self
                    .world
                    .ticker_nbt_mut(pos, TickerKind::TrialSpawner)
                    .expect("a loaded trial spawner");
                nbt.insert("cooldown_ends_at", now.saturating_add(cooldown));
                nbt.remove("total_mobs_spawned");
                nbt.remove("next_mob_spawns_at");
                self.set_trial(pos, state, TrialPhase::WaitingForRewardEjection, ominous);
            }
            return;
        }
        if alive >= scaled(config.at_once, players)
            || now < nbt.long("next_mob_spawns_at").unwrap_or(0)
        {
            return;
        }
        let Some(data) = nbt.compound("spawn_data").cloned() else {
            return;
        };
        let Some(slot) = self.spawn_trial_mob(pos, &config, &data) else {
            return;
        };
        let mob = self.entities.mob(slot);
        let (id, at) = (mob.uuid.as_u128(), block_of(mob.pos));
        self.trial_event(SPAWNED, pos, i32::from(ominous));
        self.trial_event(MOB_APPEARED, at, i32::from(ominous));
        let nbt = self
            .world
            .ticker_nbt_mut(pos, TickerKind::TrialSpawner)
            .expect("a loaded trial spawner");
        let mut mobs = ids(nbt, "current_mobs");
        mobs.push(id);
        set_ids(nbt, "current_mobs", &mobs);
        nbt.insert("total_mobs_spawned", spawned + 1);
        nbt.insert("next_mob_spawns_at", now.saturating_add(config.interval));
        if let Some(next) = pick(
            &mut self.spawning.random,
            config.mobs.iter().map(|(weight, _)| *weight),
        ) {
            let nbt = self
                .world
                .ticker_nbt_mut(pos, TickerKind::TrialSpawner)
                .expect("a loaded trial spawner");
            nbt.insert("spawn_data", config.mobs[next].1.clone());
        }
        self.changes.record(pos, true);
    }

    /// Mobs that died, unloaded or strayed make room for more after a wait.
    fn forget_lost_mobs(&mut self, pos: BlockPos, interval: i64, now: i64) {
        let Some(nbt) = self.world.ticker_nbt(pos, TickerKind::TrialSpawner) else {
            return;
        };
        let mut mobs = ids(nbt, "current_mobs");
        let before = mobs.len();
        mobs.retain(|&id| {
            self.entities.find_mob_by_uuid(id).is_some_and(|slot| {
                let mob = self.entities.mob(slot);
                mob.health > 0. && distance_squared(pos, block_of(mob.pos)) <= LEASH * LEASH
            })
        });
        if mobs.len() < before {
            let nbt = self
                .world
                .ticker_nbt_mut(pos, TickerKind::TrialSpawner)
                .expect("a loaded trial spawner");
            set_ids(nbt, "current_mobs", &mobs);
            nbt.insert("next_mob_spawns_at", now.saturating_add(interval));
        }
    }

    fn spawn_trial_mob(&mut self, pos: BlockPos, config: &Config, data: &Compound) -> Option<Slot> {
        let entity = data.compound("entity")?;
        let ty = entity
            .str("id")
            .and_then(EntityTypeId::from_name)
            .and_then(|id| self.world.mob_registry().get(id))?;
        let at = self.spawner_point(pos, config.range, entity)?;
        // Never trace a ray to an arbitrary saved position outside the trial.
        if distance_squared(pos, block_of(at)) > LEASH * LEASH {
            return None;
        }
        let (width, height) = ty.dimensions();
        let radius = f64::from(width) * 0.5;
        let area = glowberry_data::Aabb {
            min: [at[0] - radius, at[1], at[2] - radius],
            max: [at[0] + radius, at[1] + f64::from(height), at[2] + radius],
        };
        if physics::is_stuck(&self.world, &area) {
            return None;
        }
        // Mobs never appear behind a wall.
        if !Ray::between(at, centre(pos)).sees_block(&self.world, pos) {
            return None;
        }
        if let Some(rules) = super::spawners::light_rules(data)
            && !self.spawner_allows(ty, at, Some(rules))
        {
            return None;
        }
        let slot = self.spawner_mob(ty, at, entity, data, true).ok()?;
        Arc::make_mut(self.entities.mob_mut(slot).extra.get_or_insert_default())
            .insert("PersistenceRequired", true);
        Some(slot)
    }

    /// The cooldown is stamped as the last mob falls, which also times the shutter.
    fn trial_reward_time(&self, pos: BlockPos) -> i128 {
        self.world
            .ticker_nbt(pos, TickerKind::TrialSpawner)
            .map_or(0, |nbt| {
                i128::from(nbt.long("cooldown_ends_at").unwrap_or(0))
                    - i128::from(nbt.int("target_cooldown_length").unwrap_or(36_000))
            })
    }

    fn eject_trial_reward(&mut self, pos: BlockPos, state: BlockState, ominous: bool, now: i64) {
        let since = i128::from(now) - self.trial_reward_time(pos);
        if since % i128::from(REWARD_INTERVAL) != 0 {
            return;
        }
        let Some(nbt) = self.world.ticker_nbt(pos, TickerKind::TrialSpawner) else {
            return;
        };
        let mut players = ids(nbt, "registered_players");
        if players.is_empty() {
            self.power_sound(pos, "minecraft:block.trial_spawner.close_shutter");
            if let Some(nbt) = self.world.ticker_nbt_mut(pos, TickerKind::TrialSpawner) {
                nbt.remove("ejecting_loot_table");
            }
            self.set_trial(pos, state, TrialPhase::Cooldown, ominous);
            return;
        }
        let mut table = nbt.str("ejecting_loot_table").map(Box::<str>::from);
        if table.is_none() {
            let Some(config) = self.trial_config(pos, ominous) else {
                return;
            };
            table = pick(
                &mut self.spawning.random,
                config.rewards.iter().map(|(weight, _)| *weight),
            )
            .map(|chosen| config.rewards[chosen].1.clone());
        }
        if let Some(table) = &table {
            let drops = crate::loot::command_roll(
                &mut self.world,
                table,
                &ItemStack::EMPTY,
                None,
                0.,
                Stage::beside(pos),
            );
            // Whoever it is for stays next in line if this was stopped.
            let Ok(mut drops) = drops else {
                return;
            };
            drops.retain(|stack| !stack.is_empty());
            if !drops.is_empty() {
                for stack in drops {
                    self.eject_upwards(pos, stack);
                }
                self.trial_event(EJECTED, pos, 0);
            }
        }
        players.remove(0);
        let nbt = self
            .world
            .ticker_nbt_mut(pos, TickerKind::TrialSpawner)
            .expect("a loaded trial spawner");
        set_ids(nbt, "registered_players", &players);
        if let Some(table) = table {
            nbt.insert("ejecting_loot_table", Tag::String(table));
        }
    }

    /// Every so often an item forms above a mob or a player and falls on them.
    fn drop_ominous_item(&mut self, pos: BlockPos, config: &Config, now: i64) {
        let items = self.ominous_items(pos, &config.ominous_items);
        let Some(chosen) = pick(
            &mut self.spawning.random,
            items.iter().map(|item| item.count()),
        ) else {
            return;
        };
        let Some(nbt) = self.world.ticker_nbt(pos, TickerKind::TrialSpawner) else {
            return;
        };
        if now < nbt.long("cooldown_ends_at").unwrap_or(0) {
            return;
        }
        // Anyone in play will do, whether or not they joined the trial.
        let range = f64::from(nbt.int("required_player_range").unwrap_or(REQUIRED_RANGE));
        if !self.players.iter().any(|player| {
            !player.vitals.is_dead()
                && matches!(player.game_mode, GameMode::Survival | GameMode::Adventure)
                && super::mobs::distance_squared(player.position, centre(pos)) <= range * range
        }) {
            return;
        }
        let mobs = ids(nbt, "current_mobs");
        let players = ids(nbt, "registered_players");
        let random = &mut self.spawning.random;
        let above = if random.next_bool() {
            let targets: Vec<_> = mobs
                .iter()
                .filter_map(|&id| self.entities.find_mob_by_uuid(id))
                .map(|slot| {
                    let mob = self.entities.mob(slot);
                    (mob.pos, mob.bbox().max[1] - mob.bbox().min[1])
                })
                .collect();
            self.pick_target(&targets)
        } else {
            let targets: Vec<_> = players
                .iter()
                .filter_map(|&id| {
                    self.players
                        .iter()
                        .find(|player| player.uuid.as_u128() == id)
                })
                .map(|player| {
                    let area = player.hitbox();
                    (player.position, area.max[1] - area.min[1])
                })
                .collect();
            self.pick_target(&targets)
        };
        let Some((feet, height)) = above else {
            return;
        };
        let random = &mut self.spawning.random;
        let rise = height + 1. + f64::from(random.below(4));
        let end = [feet[0], feet[1] + rise, feet[2]];
        let spot = match Ray::between(feet, end).collision(&self.world) {
            Some((roof, _)) => BlockPos::new(roof.x, roof.y - 1, roof.z),
            None => block_of(end),
        };
        let delay = i64::from(60 + random.below(61));
        let pitch = 1. + (random.next_f32() - random.next_f32()) * 0.2;
        let item = items[chosen].with_count(1);
        let uuid = crate::host::uuid().as_u128();
        self.spawn_ominous_item(OminousItem::new(uuid, centre(spot), item, delay));
        self.entity_sound_from(
            "minecraft:block.trial_spawner.spawn_item_begin",
            centre(spot),
            1.,
            pitch,
            Sound::BLOCKS,
        );
        if let Some(nbt) = self.world.ticker_nbt_mut(pos, TickerKind::TrialSpawner) {
            nbt.insert("cooldown_ends_at", now.saturating_add(ITEM_INTERVAL));
        }
    }

    fn pick_target(&mut self, targets: &[([f64; 3], f64)]) -> Option<([f64; 3], f64)> {
        match targets {
            [] => None,
            [only] => Some(*only),
            many => Some(many[self.spawning.random.below(many.len() as i32) as usize]),
        }
    }

    /// Spawners in the same cell of a coarse grid share one set of items, so
    /// a chamber's trials rain the same things.
    fn ominous_items(&self, pos: BlockPos, table: &str) -> Vec<ItemStack> {
        let [x, y, z] = ITEM_CELL;
        let cell = BlockPos::new(
            pos.x.div_euclid(x),
            pos.y.div_euclid(y),
            pos.z.div_euclid(z),
        );
        let seed = self.world.seed().wrapping_add(cell.packed());
        let random = &mut CarverRandom::new(seed);
        let items = crate::loot::seeded_roll(&self.world, table, 0., random, Stage::beside(pos));
        items.unwrap_or_else(crate::loot::Stock::take)
    }

    pub(super) fn eject_upwards(&mut self, pos: BlockPos, stack: ItemStack) {
        let random = &mut self.spawning.random;
        let up = glowberry_data::property::Direction::Up;
        let (position, velocity) = ejection(pos, up, EJECT_SPREAD, || random.next_f64());
        self.spawn_item(position, velocity, stack, 0, None);
    }
}

#[cfg(test)]
pub(super) mod tests;
