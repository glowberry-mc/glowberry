//! Vaults. Like a spawner, a vault's saved block entity is its whole state. A
//! vault with nobody near looks for players once a second and leaves its chunk
//! clean.

use glowberry_data::{
    BlockState,
    property::{OMINOUS, VAULT_STATE, VaultPhase},
};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{
    item::ItemStack,
    packets::{
        block::{BlockPos, Hand},
        play::GameMode,
    },
};

use super::{
    Game,
    bows::hand_slot,
    trials::{block_of, distance_squared, ids, set_ids},
};
use crate::game::tables::{Cast, Stage, Who};
use crate::{block::UseResult, block_entity::TickerKind};

const INTERVAL: i64 = 20;
const UNLOCK_DELAY: i64 = 14;
/// A vault complains about wrong items at most this often.
const REFUSAL_INTERVAL: i64 = 15;
/// It forgets whom it paid first once it has paid more players than this.
const MAX_PAID: usize = 128;

const ACTIVATED: i32 = 3015;
const DEACTIVATED: i32 = 3016;
const EJECTED: i32 = 3017;

const NEXT_UPDATE: &str = "state_updating_resumes_at";

struct Config {
    table: Box<str>,
    /// What the cage shows items from, if that isn't the loot itself.
    display: Option<Box<str>>,
    activation: f64,
    deactivation: f64,
    /// Without a key nothing opens the vault and its cage stays empty.
    key: ItemStack,
}

impl Config {
    fn read(nbt: Option<&Compound>) -> Self {
        let text = |key| nbt.and_then(|nbt| nbt.str(key)).map(Box::from);
        let range = |key, default| nbt.and_then(|nbt| nbt.double(key)).unwrap_or(default);
        let key = match nbt {
            None => glowberry_data::ItemId::from_name("minecraft:trial_key")
                .map_or(ItemStack::EMPTY, |key| ItemStack::new(key, 1, None)),
            Some(nbt) => nbt.compound("key_item").map_or(ItemStack::EMPTY, item),
        };
        Self {
            table: text("loot_table")
                .unwrap_or_else(|| "minecraft:chests/trial_chambers/reward".into()),
            display: text("override_loot_table_to_display"),
            activation: range("activation_range", 4.),
            deactivation: range("deactivation_range", 4.5),
            key,
        }
    }
}

fn item(nbt: &Compound) -> ItemStack {
    ItemStack::from_nbt(nbt).unwrap_or(ItemStack::EMPTY)
}

fn saved(stack: &ItemStack) -> Compound {
    stack
        .to_nbt(|component| {
            tracing::warn!(
                component = component.name(),
                "vault item component has no saved form"
            );
        })
        .unwrap_or_default()
}

/// The part named `key`, made if it's missing.
fn part<'a>(nbt: &'a mut Compound, key: &str) -> &'a mut Compound {
    if nbt.compound(key).is_none() {
        nbt.insert(key, Compound::new());
    }
    nbt.compound_mut(key).expect("just inserted")
}

impl Game {
    fn vault(&self, pos: BlockPos) -> Option<&Compound> {
        self.world.ticker_nbt(pos, TickerKind::Vault)
    }

    fn vault_part(&mut self, pos: BlockPos, key: &str) -> &mut Compound {
        let nbt = self
            .world
            .ticker_nbt_mut(pos, TickerKind::Vault)
            .expect("a loaded vault");
        part(nbt, key)
    }

    pub(super) fn tick_vault(&mut self, pos: BlockPos) {
        let state = self.world.block(pos);
        let (Some(phase), Some(nbt)) = (state.get(VAULT_STATE), self.vault(pos)) else {
            return;
        };
        let now = self.world.game_time();
        let next = nbt
            .compound("server_data")
            .and_then(|data| data.long(NEXT_UPDATE));
        if phase == VaultPhase::Active && now % INTERVAL == 0 {
            let config = Config::read(nbt.compound("config"));
            self.show_vault_item(pos, &config);
        }
        let resting = matches!(phase, VaultPhase::Inactive | VaultPhase::Active);
        let due = next.is_none_or(|next| {
            // While a save has yet to copy the chunk the time can't move on,
            // so the looks count on from it.
            now >= next
                && (!resting
                    || now.abs_diff(next).is_multiple_of(INTERVAL as u64)
                    || self
                        .world
                        .ticker_nbt_quietly(pos, TickerKind::Vault)
                        .is_some())
        });
        if !due {
            return;
        }
        match phase {
            VaultPhase::Inactive | VaultPhase::Active => {
                if !self.look_for_openers(pos, state, phase) {
                    // Vanilla saves the chunk for this at every look. It only
                    // has to be right when something else saves it.
                    let noted = self.world.ticker_nbt_quietly(pos, TickerKind::Vault);
                    if let Some(nbt) = noted {
                        part(nbt, "server_data").insert(NEXT_UPDATE, now.saturating_add(INTERVAL));
                    }
                    return;
                }
            }
            VaultPhase::Unlocking => {
                self.power_sound(pos, "minecraft:block.vault.open_shutter");
                self.set_vault(pos, state, VaultPhase::Ejecting);
            }
            VaultPhase::Ejecting => self.eject_vault_item(pos, state),
        }
        self.vault_part(pos, "server_data")
            .insert(NEXT_UPDATE, now.saturating_add(INTERVAL));
    }

    fn set_vault(&mut self, pos: BlockPos, state: BlockState, phase: VaultPhase) {
        self.set_ticker_block(pos, state.with(VAULT_STATE, phase).expect("a vault state"));
    }

    /// The unpaid players near the vault, whom its particles reach for.
    fn openers(&self, pos: BlockPos, range: f64) -> Vec<u128> {
        let paid = self
            .vault(pos)
            .and_then(|nbt| nbt.compound("server_data"))
            .map_or(Vec::new(), |data| ids(data, "rewarded_players"));
        self.players
            .iter()
            .filter(|player| {
                player.game_mode != GameMode::Spectator
                    && !player.body_gone()
                    && (distance_squared(pos, block_of(player.position)) as f64) < range * range
            })
            .map(|player| player.uuid.as_u128())
            .filter(|id| !paid.contains(id))
            .collect()
    }

    /// Wakes the vault or lets it sleep. Answers whether anything changed.
    fn look_for_openers(&mut self, pos: BlockPos, state: BlockState, phase: VaultPhase) -> bool {
        let Some(nbt) = self.vault(pos) else {
            return false;
        };
        let config = Config::read(nbt.compound("config"));
        let known = nbt
            .compound("shared_data")
            .map_or(Vec::new(), |data| ids(data, "connected_players"));
        let range = if phase == VaultPhase::Inactive {
            config.activation
        } else {
            config.deactivation
        };
        let found = self.openers(pos, range);
        let changed = found != known;
        if changed {
            set_ids(
                self.vault_part(pos, "shared_data"),
                "connected_players",
                &found,
            );
        }
        let ominous = i32::from(state.get(OMINOUS) == Some(true));
        match (phase, found.is_empty()) {
            (VaultPhase::Active, false) | (VaultPhase::Inactive, true) => {
                if changed {
                    self.changes.record(pos, true);
                }
                return changed;
            }
            (_, true) => {
                self.trial_event(DEACTIVATED, pos, ominous);
                self.vault_part(pos, "shared_data").remove("display_item");
                self.set_vault(pos, state, VaultPhase::Inactive);
            }
            (_, false) => {
                self.trial_event(ACTIVATED, pos, ominous);
                self.show_vault_item(pos, &config);
                self.set_vault(pos, state, VaultPhase::Active);
            }
        }
        true
    }

    /// Puts another of the possible rewards in the cage.
    fn show_vault_item(&mut self, pos: BlockPos, config: &Config) {
        if config.key.is_empty() {
            return;
        }
        let table = config.display.as_deref().unwrap_or(&config.table);
        let random = &mut self.spawning.random;
        let stage = Stage::beside(pos);
        let shown = match crate::loot::seeded_roll(&self.world, table, 0., random, stage) {
            Ok(items) if !items.is_empty() => {
                saved(&items[random.below(items.len() as i32) as usize])
            }
            _ => return,
        };
        self.vault_part(pos, "shared_data")
            .insert("display_item", shown);
        self.changes.record(pos, true);
    }

    fn eject_vault_item(&mut self, pos: BlockPos, state: BlockState) {
        let data = self.vault_part(pos, "server_data");
        let total = data.int("total_ejections_needed").unwrap_or(0);
        let mut items = data.list("items_to_eject").unwrap_or_default().to_vec();
        let Some(stack) = items.pop() else {
            data.remove("items_to_eject");
            data.remove("total_ejections_needed");
            self.power_sound(pos, "minecraft:block.vault.close_shutter");
            self.look_for_openers(pos, state, VaultPhase::Ejecting);
            return;
        };
        let left = items.len() as i32;
        let next = items.last().cloned();
        if items.is_empty() {
            data.remove("items_to_eject");
        } else {
            data.insert("items_to_eject", items);
        }
        let shared = self.vault_part(pos, "shared_data");
        match next {
            Some(next) => shared.insert("display_item", next),
            None => shared.remove("display_item"),
        };
        if let Some(stack) = stack.as_compound().map(item) {
            self.eject_upwards(pos, stack);
        }
        self.trial_event(EJECTED, pos, 0);
        self.vault_sound(pos, "eject_item", ejection_pitch(total, left));
        self.changes.record(pos, true);
    }

    fn vault_sound(&mut self, pos: BlockPos, name: &str, pitch: f32) {
        let at = [pos.x, pos.y, pos.z].map(|axis| f64::from(axis) + 0.5);
        self.entity_sound_from(
            format!("minecraft:block.vault.{name}").as_str(),
            at,
            1.,
            pitch,
            glowberry_protocol::packets::block::Sound::BLOCKS,
        );
    }

    /// Offers the held item to the vault. Answers whether the click was spent.
    pub(super) fn use_vault(&mut self, index: usize, pos: BlockPos, hand: Hand) -> bool {
        let state = self.world.block(pos);
        if state.get(VAULT_STATE) != Some(VaultPhase::Active) {
            return false;
        }
        let player = &self.players[index];
        let slot = hand_slot(player, hand);
        let held = player.inventory.slot(slot);
        if held.is_empty() || player.sneaking {
            return false;
        }
        let held = held.clone();
        let id = player.uuid.as_u128();
        let Some(nbt) = self.vault(pos) else {
            return false;
        };
        let config = Config::read(nbt.compound("config"));
        let paid = nbt
            .compound("server_data")
            .map_or(Vec::new(), |data| ids(data, "rewarded_players"));
        if !config.key.is_empty() {
            let fits = held.count() >= config.key.count()
                && crate::inventory::same_kind(&held, &config.key);
            if !fits {
                self.refuse(pos, "insert_item_fail");
            } else if paid.contains(&id) {
                self.refuse(pos, "reject_rewarded_player");
            } else {
                self.open_vault(index, pos, state, &config, hand, paid);
            }
        }
        self.block_criteria(index, pos, state, &held, UseResult::Consumed);
        true
    }

    fn refuse(&mut self, pos: BlockPos, sound: &str) {
        let now = self.world.game_time();
        self.vault_refusals
            .retain(|(_, at)| (0..REFUSAL_INTERVAL).contains(&now.saturating_sub(*at)));
        if !self.vault_refusals.iter().any(|(at, _)| *at == pos) {
            self.vault_refusals.push((pos, now));
            self.vault_sound(pos, sound, 1.);
        }
    }

    fn open_vault(
        &mut self,
        index: usize,
        pos: BlockPos,
        state: BlockState,
        config: &Config,
        hand: Hand,
        mut paid: Vec<u128>,
    ) {
        let luck = self.players[index].luck();
        let items = crate::loot::command_roll(
            &mut self.world,
            &config.table,
            &ItemStack::EMPTY,
            None,
            luck,
            Stage::when(|| {
                let player = &self.players[index];
                let cast = Cast::around(&self.players, &self.entities);
                Stage::new(cast.by(Who::Player(player)))
                    .at(super::survival::block_centre(pos))
                    .with(match hand {
                        Hand::Off => player.inventory.off_hand(),
                        Hand::Main => player.inventory.main_hand(),
                    })
            }),
        );
        // Whoever gets nothing keeps the key.
        let Ok(mut items) = items else {
            return;
        };
        items.retain(|stack| !stack.is_empty());
        if items.is_empty() {
            return;
        }
        let player = &mut self.players[index];
        player.statistics.used(config.key.item());
        player
            .inventory
            .consume(hand == Hand::Off, config.key.count());
        paid.push(player.uuid.as_u128());
        if paid.len() > MAX_PAID {
            paid.remove(0);
        }
        let items: Vec<_> = items
            .iter()
            .map(|stack| Tag::compound(saved(stack)))
            .collect();
        let shown = items.last().cloned().expect("some loot");
        let resumes = self.world.game_time().saturating_add(UNLOCK_DELAY);
        let data = self.vault_part(pos, "server_data");
        set_ids(data, "rewarded_players", &paid);
        data.insert("total_ejections_needed", items.len() as i32);
        data.insert("items_to_eject", items);
        data.insert(NEXT_UPDATE, resumes);
        let openers = self.openers(pos, config.deactivation);
        let shared = self.vault_part(pos, "shared_data");
        shared.insert("display_item", shown);
        set_ids(shared, "connected_players", &openers);
        self.vault_sound(pos, "insert_item", 1.);
        self.set_vault(pos, state, VaultPhase::Unlocking);
    }
}

fn ejection_pitch(total: i32, left: i32) -> f32 {
    // A reload forgets the total. Vanilla still divides by -1 in that case.
    let progress = if total == 1 {
        1.
    } else {
        1. - left as f32 / (total as f32 - 1.)
    };
    0.8 + 0.4 * progress
}

#[test]
fn vault_pitch_handles_missing_and_extreme_saved_totals() {
    assert_eq!(ejection_pitch(0, 3), 2.4);
    assert_eq!(ejection_pitch(i32::MIN, 3), 1.2);
}
