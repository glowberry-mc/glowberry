//! Survival on the game thread: game modes, digging blocks over time,
//! drops and tool wear, damage, hunger, death and respawning.

use glowberry_block_updates::scheduled::TickStorage;
use glowberry_data::{
    BlockState, DeathMessage, EntityTypeId, MiningModifiers, property::Direction, tags,
};
use glowberry_data::{enchantments::ValueKind, tags::damage_type as damage_tags};
use glowberry_mod_api as native;
use glowberry_protocol::{
    Text, encode,
    item::{Component, ComponentType, ItemStack},
    packets::{
        block::{
            BlockDestruction, BlockPos, BlockUpdate, LevelEvent, PlayerAction, PlayerActionKind,
        },
        inventory::SetHeldSlot,
        play::{self, GameMode},
    },
};

use super::{
    ChunkSender, Game, Player, View,
    effects::Living,
    fixtures::{Blow, Force},
    projectiles::HitSource,
    send_effects,
};
use crate::game::tables::{Cast, Stage, Who};
use crate::{
    block::{self, Actor, BlockWorld, DirectionExt},
    block_entity::{BlockEntityData, StorageKind},
    enchantments::{self as enchanting, Context as EnchantContext},
    entity::{item::BLOCK_DROP_DELAY, physics},
    loot::{self, Breaking},
    vitals::{self, DamageKind, Vitals},
    world::{Dimension, chunk::ChunkPos, fluid, scheduled::Kind},
};

fn attributed_death(key: String, victim: Text, killer: Text, weapon: Option<&ItemStack>) -> Text {
    if let Some(stack) = weapon
        && let Some(Some(Component::Text(_))) =
            enchanting::component(stack, "minecraft:custom_name")
    {
        let item = super::commands::item_display_name(stack);
        return Text::translate(
            format!("{key}.item"),
            [victim.into(), killer.into(), item.into()],
        );
    }
    Text::translate(key, [victim.into(), killer.into()])
}

#[derive(Clone, Copy)]
pub(super) enum Stance {
    Standing,
    Crouching,
    Crawling,
}

impl Stance {
    pub(super) fn height(self) -> f32 {
        match self {
            Self::Standing => 1.8,
            Self::Crouching => 1.5,
            Self::Crawling => 0.6,
        }
    }

    pub(super) fn eye_height(self) -> f32 {
        match self {
            Self::Standing => 1.62_f32,
            Self::Crouching => 1.27_f32,
            Self::Crawling => 0.4_f32,
        }
    }
}

/// Vanilla's per-player digging state.
pub(super) struct Digging {
    /// Ticks the player has existed: the clock digging is timed against.
    ticks: i32,
    /// Digging the block at `pos` now.
    active: bool,
    /// The block last dug, kept after digging stops, as vanilla keeps it.
    pos: BlockPos,
    start: i32,
    direction: Direction,
    /// A block the client finished before the server thought it could, to
    /// break once the server agrees, with the value vanilla times it by.
    delayed: Option<(BlockPos, i32)>,
    /// The crack stage others were last shown.
    last_stage: i32,
}

impl Default for Digging {
    fn default() -> Self {
        Self {
            ticks: 0,
            active: false,
            pos: BlockPos::new(0, 0, 0),
            start: 0,
            direction: Direction::Down,
            delayed: None,
            last_stage: -1,
        }
    }
}

struct ModBreak<'a> {
    game: &'a mut Game,
    index: usize,
}

impl native::BlockBreak for ModBreak<'_> {
    fn client(&mut self, handle: native::ClientHandle, action: native::ClientAction) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            handle.0 < self.game.clients.len()
                && self.game.client_action(
                    self.index,
                    super::client::Owner::Native(handle.0),
                    action,
                )
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (handle, action);
            false
        }
    }

    fn sneaking(&self) -> bool {
        self.game.players[self.index].sneaking
    }

    fn held_item_has_tag(&self, tag: native::TagKey) -> bool {
        let item = self.game.players[self.index].inventory.main_hand().item();
        glowberry_data::TagKey::from_indices(tag.0, tag.1, "minecraft:item")
            .is_some_and(|tag| tag.contains(item.0))
    }

    fn block(&self, pos: native::BlockPos) -> native::BlockState {
        native::BlockState(self.game.world.block(BlockPos::new(pos.x, pos.y, pos.z)).0)
    }

    fn block_has_tag(&self, state: native::BlockState, tag: native::TagKey) -> bool {
        checked_state(state).is_some_and(|state| {
            glowberry_data::TagKey::from_indices(tag.0, tag.1, "minecraft:block")
                .is_some_and(|tag| tag.contains(state.block().0))
        })
    }

    fn property(&self, state: native::BlockState, name: &str) -> Option<&'static str> {
        checked_state(state)?.get_str(name)
    }

    fn break_block(&mut self, pos: native::BlockPos, expected: native::BlockState) -> bool {
        let pos = BlockPos::new(pos.x, pos.y, pos.z);
        let state = self.game.world.block(pos);
        if state.0 != expected.0
            || state.data().is_air()
            || self.game.spawn_protects(self.index, pos)
        {
            return false;
        }
        let player = &self.game.players[self.index];
        let tool = player.inventory.main_hand();
        let cost = mining_wear(tool, state);
        if player.game_mode != GameMode::Creative
            && cost != 0
            && tool_damage(tool)
                .is_some_and(|(damage, max)| damage.saturating_add(i32::from(cost)) >= max)
        {
            return false;
        }
        self.game
            .break_one(self.index, pos, false)
            .is_some_and(|(_, removed)| removed)
    }
}

fn checked_state(state: native::BlockState) -> Option<BlockState> {
    BlockState::from_id(state.0)
}

struct MiningTool {
    speed: f32,
    correct: bool,
    wear: u16,
}

fn mining_tool(stack: &ItemStack, state: BlockState) -> Option<MiningTool> {
    use glowberry_protocol::item::ComponentValue as V;
    let block = state.block();
    let stock = stack.item().tool();
    let wears = if stock.is_some_and(|tool| tool.wear_except_fire) {
        !tags::block::FIRE.contains(block.0)
    } else {
        block.data().destroy_speed != 0.
    };
    use glowberry_protocol::item::ComponentType;
    static ID: std::sync::LazyLock<ComponentType> =
        std::sync::LazyLock::new(|| ComponentType::from_name("minecraft:tool").unwrap());
    let patch = stack.patch().and_then(|patch| patch.get(*ID));
    let Some(patch) = patch else {
        let tool = stock?;
        return Some(MiningTool {
            speed: tool.mining_speed(block),
            correct: tool.can_harvest(block),
            wear: if wears { tool.damage_per_block } else { 0 },
        });
    };
    let Component::Other(V::Record(fields)) = patch? else {
        return None;
    };
    let [V::List(rules), V::Float(default), V::VarInt(cost), _] = &**fields else {
        return None;
    };
    // Each field takes its first matching rule, which may be different for speed and drops.
    let mut speed = None;
    let mut correct = None;
    for rule in rules {
        let V::Record(fields) = rule else { continue };
        let [blocks, V::Optional(rate), V::Optional(harvest)] = &**fields else {
            continue;
        };
        let applies = match blocks {
            V::RegistryTag(name) => glowberry_data::TagKey::lookup("minecraft:block", name)
                .is_some_and(|tag| tag.contains(block.0)),
            V::RegistryList(ids) => ids.contains(&V::VarInt(i32::from(block.0))),
            _ => false,
        };
        if !applies {
            continue;
        }
        if let Some(V::Float(bits)) = rate.as_deref() {
            speed.get_or_insert(f32::from_bits(*bits));
        }
        if let Some(V::Bool(value)) = harvest.as_deref() {
            correct.get_or_insert(*value);
        }
        if speed.is_some() && correct.is_some() {
            break;
        }
    }
    Some(MiningTool {
        speed: speed.unwrap_or(f32::from_bits(*default)),
        correct: correct.unwrap_or(false),
        wear: if wears {
            (*cost).clamp(0, i32::from(u16::MAX)) as u16
        } else {
            0
        },
    })
}

fn mining_wear(tool: &ItemStack, state: BlockState) -> u16 {
    mining_tool(tool, state).map_or(0, |tool| tool.wear)
}

pub(crate) fn tool_damage(tool: &ItemStack) -> Option<(i32, i32)> {
    if tool.has_unit_component("minecraft:unbreakable") {
        return None;
    }
    let max = tool.integer_component(
        "minecraft:max_damage",
        tool.item().max_damage().map(i32::from),
    )?;
    let damage = tool
        .integer_component("minecraft:damage", Some(0))
        .unwrap_or(0);
    Some((damage, max))
}

impl Player {
    pub(super) fn may_fly(&self) -> bool {
        matches!(self.game_mode, GameMode::Creative | GameMode::Spectator)
    }

    pub(super) fn abilities(&self) -> play::PlayerAbilities {
        play::PlayerAbilities {
            flying: self.flying,
            fly_speed: self.fly_speed,
            walk_speed: self.walk_speed,
            ..play::PlayerAbilities::for_game_mode(self.game_mode)
        }
    }

    fn eye_position(&self) -> [f64; 3] {
        self.actor().eye_position()
    }

    /// Sends health and food if they changed since the client last heard,
    /// as vanilla checks each tick.
    pub(super) fn sync_vitals(&mut self) {
        let v = &self.vitals;
        let now = (v.health, v.food, v.saturation == 0.0);
        if self.sent_vitals != Some(now) {
            self.send(&play::SetHealth {
                health: v.health,
                food: v.food,
                saturation: v.saturation,
            });
            self.statistics.scores_changed = true;
            self.sent_vitals = Some(now);
        }
    }
}

/// Both effects cap fall damage, but only a charge counts for Who Needs Rockets.
#[derive(Clone, Copy)]
pub(super) enum WindOrigin {
    Charge(f64),
    Smash(f64),
}

impl Game {
    /// Puts a player in a game mode. Returns false if they were already in it.
    pub(super) fn set_game_mode(&mut self, index: usize, mode: GameMode) -> bool {
        let previous = self.players[index].game_mode;
        if previous == mode {
            return false;
        }
        if previous == GameMode::Spectator || mode == GameMode::Spectator {
            self.release_camera(index);
            self.players[index].request_area = true;
            self.views_changed = true;
            self.cancel_bow(index);
            self.close_open_container(index, true);
        }
        if mode == GameMode::Spectator {
            self.dismount(index);
        }
        let was_sleeping = mode == GameMode::Spectator && self.wake_without_progress(index);
        let player = &mut self.players[index];
        player.previous_game_mode = Some(player.game_mode);
        player.game_mode = mode;
        player
            .inventory
            .set_creative_mode(mode == GameMode::Creative);
        let crouching = player.crouching();
        player.flying = match mode {
            GameMode::Spectator => true,
            GameMode::Creative if previous == GameMode::Spectator => {
                player.has_flight_clearance(&self.world, &self.entities)
            }
            GameMode::Creative => player.flying,
            _ => false,
        };
        player.send(&play::GameEvent {
            kind: play::GameEventKind::ChangeGameMode,
            param: mode as i32 as f32,
        });
        player.send(&player.abilities());
        let uuid = player.uuid;
        if crouching != player.crouching()
            || previous == GameMode::Spectator
            || mode == GameMode::Spectator
        {
            self.fit_stance(index);
            self.sync_player_use(index);
        }
        self.broadcast(&play::PlayerInfoGameMode(&[(uuid, mode)]));
        if previous == GameMode::Creative || mode == GameMode::Creative {
            let mut changed = super::attributes::AttributeSet::default();
            changed.insert("minecraft:block_interaction_range");
            changed.insert("minecraft:entity_interaction_range");
            self.send_player_attributes(index, changed);
        }
        if previous == GameMode::Spectator || mode == GameMode::Spectator {
            self.sleep_progress(was_sleeping);
        }
        true
    }

    /// A survival or adventure player's dig packets. Creative players break
    /// blocks outright on the first.
    pub(super) fn dig(&mut self, index: usize, action: PlayerAction) {
        let player = &self.players[index];
        let pos = action.pos;
        if !player.actor().can_reach(pos) {
            if player.digging.active && action.action == PlayerActionKind::AbortDestroyBlock {
                self.abort_digging(index, pos);
            }
            return;
        }
        if pos.y > self.world.max_y() {
            self.resend_block(index, pos);
            return;
        }
        match action.action {
            PlayerActionKind::StartDestroyBlock => self.start_digging(index, pos, action.direction),
            PlayerActionKind::ChangeDestroyDirection => {
                self.players[index].digging.direction = action.direction;
            }
            PlayerActionKind::StopDestroyBlock => self.stop_digging(index, pos),
            PlayerActionKind::AbortDestroyBlock => self.abort_digging(index, pos),
            _ => {}
        }
    }

    fn resend_block(&self, index: usize, pos: BlockPos) {
        self.players[index].send(&BlockUpdate {
            pos,
            state: self.world.block(pos),
        });
    }

    fn start_digging(&mut self, index: usize, pos: BlockPos, direction: Direction) {
        // Vanilla checks this first, creative included, and only says so: the
        // sequence acknowledgement undoes whatever the client predicted.
        if !self.world.border().contains(pos) {
            self.resend_block(index, pos);
            return;
        }
        if self.spawn_protects(index, pos) {
            self.players[index].send(&play::SystemChat {
                text: &super::spawn_protection_message(pos),
                overlay: true,
            });
            return;
        }
        let mode = self.players[index].game_mode;
        if mode == GameMode::Creative {
            if self.debug_stick(index, pos, super::Hand::Main, true)
                || !self.destroy_block(index, pos)
            {
                self.resend_block(index, pos);
            }
            return;
        }
        if !self.players[index].can_break(&self.world, pos) {
            self.resend_block(index, pos);
            return;
        }
        let state = self.world.block(pos);
        let air = state.data().is_air();
        if !air {
            if state.block().name() == "minecraft:note_block" {
                self.players[index]
                    .statistics
                    .custom(glowberry_data::custom_stat::PLAY_NOTEBLOCK);
            }
            let mut level = blocks!(self);
            (self.rules.behaviour(state).attack)(&mut level, pos, state);
            let effects = level.effects;
            self.apply_effects(effects);
        }
        let progress = if air {
            1.0
        } else {
            self.dig_progress(index, state)
        };
        let digging = &mut self.players[index].digging;
        digging.start = digging.ticks;
        if !air && progress >= 1.0 {
            if !self.destroy_block(index, pos) {
                self.resend_block(index, pos);
            }
            return;
        }
        if digging.active {
            let old = digging.pos;
            self.resend_block(index, old);
        }
        let digging = &mut self.players[index].digging;
        digging.active = true;
        digging.pos = pos;
        digging.direction = direction;
        let stage = (progress * 10.0) as i32;
        digging.last_stage = stage;
        self.show_cracks(index, pos, stage);
    }

    fn stop_digging(&mut self, index: usize, pos: BlockPos) {
        let digging = &self.players[index].digging;
        if pos != digging.pos {
            return;
        }
        let spent = digging.ticks - digging.start;
        let state = self.world.block(pos);
        if state.data().is_air() {
            return;
        }
        // The client may finish a little early: vanilla allows 70%.
        let progress = self.dig_progress(index, state) * (spent + 1) as f32;
        let digging = &mut self.players[index].digging;
        if progress >= 0.7 {
            digging.active = false;
            self.show_cracks(index, pos, -1);
            if !self.destroy_block(index, pos) {
                self.resend_block(index, pos);
            }
        } else if digging.delayed.is_none() {
            digging.active = false;
            digging.delayed = Some((pos, digging.start));
        }
    }

    fn abort_digging(&mut self, index: usize, pos: BlockPos) {
        let digging = &mut self.players[index].digging;
        digging.active = false;
        let old = digging.pos;
        if old != pos {
            self.show_cracks(index, old, -1);
        }
        self.show_cracks(index, pos, -1);
    }

    /// One tick of digging, as vanilla's per-player game mode ticks it.
    pub(super) fn tick_digging(&mut self, index: usize) {
        let digging = &mut self.players[index].digging;
        digging.ticks = digging.ticks.wrapping_add(1);
        if let Some((pos, start)) = digging.delayed {
            let state = self.world.block(pos);
            if state.data().is_air() {
                self.players[index].digging.delayed = None;
            } else {
                let spent = self.players[index].digging.ticks.wrapping_sub(start);
                if self.advance_cracks(index, state, pos, spent) >= 1.0 {
                    self.players[index].digging.delayed = None;
                    if !self.destroy_block(index, pos) {
                        self.resend_block(index, pos);
                    }
                }
            }
        } else if digging.active {
            let pos = digging.pos;
            let spent = digging.ticks - digging.start;
            let direction = digging.direction;
            let state = self.world.block(pos);
            if state.data().is_air() {
                self.show_cracks(index, pos, -1);
                let digging = &mut self.players[index].digging;
                digging.last_stage = -1;
                digging.active = false;
            } else {
                let event = if spent % 4 == 0 {
                    LevelEvent::DIG_SOUND
                } else {
                    LevelEvent::DIG_PARTICLES
                };
                self.advance_cracks(index, state, pos, spent);
                let event = LevelEvent {
                    event,
                    pos,
                    data: block::direction_index(direction),
                    global: false,
                };
                send_effects(
                    &self.players,
                    &mut self.rng,
                    vec![block::Effect::Event {
                        except: None,
                        event,
                    }],
                );
            }
        }
    }

    fn advance_cracks(
        &mut self,
        index: usize,
        state: BlockState,
        pos: BlockPos,
        spent: i32,
    ) -> f32 {
        let progress = self.dig_progress(index, state) * (spent as f32 + 1.0);
        let stage = (progress * 10.0) as i32;
        if stage != self.players[index].digging.last_stage {
            self.show_cracks(index, pos, stage);
            self.players[index].digging.last_stage = stage;
        }
        progress
    }

    /// Shows a player's cracks in a block to everyone else within 32 blocks.
    fn show_cracks(&self, index: usize, pos: BlockPos, stage: i32) {
        let breaker = &self.players[index];
        let body = encode(&BlockDestruction {
            breaker_id: breaker.entity_id,
            pos,
            // Vanilla writes the stage as a byte, so -1 clears.
            progress: stage as u8,
        });
        let at = [pos.x, pos.y, pos.z].map(f64::from);
        for other in self
            .players
            .iter()
            .filter(|p| p.entity_id != breaker.entity_id)
        {
            let distance_sq: f64 = (0..3).map(|i| (at[i] - other.position[i]).powi(2)).sum();
            if distance_sq < 32.0 * 32.0 {
                other.send_bytes(body.clone());
            }
        }
    }

    /// The share of the block a player digs each tick.
    pub(super) fn dig_progress(&self, index: usize, state: BlockState) -> f32 {
        let player = &self.players[index];
        let tool = player.inventory.main_hand();
        let modifiers = MiningModifiers {
            on_ground: player.on_ground,
            haste: player
                .effects
                .level("minecraft:haste")
                .max(player.effects.level("minecraft:conduit_power"))
                .min(255) as u8,
            mining_fatigue: player.effects.level("minecraft:mining_fatigue").min(255) as u8,
        };
        let efficiency = player.tuned("minecraft:mining_efficiency", || {
            enchanting::attribute_value(tool, enchanting::MAIN, "minecraft:mining_efficiency", 0.0)
        }) as f32;
        let submerged = if physics::eyes_in_water(&self.world, player.eye_position()) {
            player.tuned("minecraft:submerged_mining_speed", || {
                enchanting::attribute_value(
                    player.inventory.slot(5),
                    enchanting::HEAD,
                    "minecraft:submerged_mining_speed",
                    0.2,
                )
            }) as f32
        } else {
            1.0
        };
        let speed = player.tuned("minecraft:block_break_speed", || 1.0) as f32;
        let tool = mining_tool(tool, state);
        let rate = tool.as_ref().map_or(1., |t| t.speed);
        modifiers.progress(
            state.block(),
            rate,
            tool.is_some_and(|t| t.correct),
            efficiency,
            submerged,
        ) * speed
    }

    /// Breaks the block at `pos` as if it had lost its support, with whatever
    /// it held. Returns whether there was one.
    pub(crate) fn demolish(&mut self, pos: BlockPos) -> bool {
        let state = self.world.block(pos);
        if state.data().is_air() {
            return false;
        }
        let mut level = blocks!(self);
        // Its table can ask about what it holds, so that goes first. A
        // shulker box takes its contents along.
        loot::shed(&mut level, pos, state);
        let contents = level
            .world_mut()
            .and_then(|world| world.remove_block_entity(pos))
            .filter(|data| {
                !matches!(data, BlockEntityData::Storage(held) if held.kind == StorageKind::ShulkerBox)
            });
        level.level_event(None, LevelEvent::DESTROY_BLOCK, pos, i32::from(state.id()));
        let broken = level.clear_block(pos);
        let effects = level.effects;
        if let Some(contents) = contents {
            self.drop_removed_block_entity(pos, state, contents);
        }
        if broken {
            blocks!(self).emit_break(pos, state);
        }
        self.apply_effects(effects);
        let drops = self.world.game_rules();
        if drops.get_bool("minecraft:block_drops", true)
            && let Some(xp) = self.rules.experience(state.block())
        {
            let [least, most] = xp.range;
            let points = self.rng.between(least.into(), most.into());
            self.spawn_experience(block_centre(pos), points as i32);
        }
        true
    }

    pub(super) fn drop_removed_block_entity(
        &mut self,
        pos: BlockPos,
        state: BlockState,
        data: crate::block_entity::BlockEntityData,
    ) {
        use crate::block_entity::BlockEntityData;

        match data {
            BlockEntityData::Storage(storage) => {
                if let Some(storage) = self.world.broken_chest(pos, state, storage) {
                    for stack in storage.into_items() {
                        self.spawn_block_drop(pos, stack);
                    }
                }
            }
            BlockEntityData::Lectern(desk) => self.spawn_block_drop(pos, desk.book),
            BlockEntityData::Display(d) => {
                let playing = d.contents.playing();
                for stack in d.into_items(pos, &mut self.world) {
                    self.spawn_block_drop(pos, stack);
                }
                if playing {
                    // The jukebox has told of its end. So does the disc.
                    self.edit_blocks(|level| crate::block::display::stop(level, pos));
                }
            }
            BlockEntityData::Campfire(fire) => {
                for stack in fire.items {
                    self.spawn_block_drop(pos, stack);
                }
            }
            BlockEntityData::Furnace(mut furnace) => {
                for stack in std::mem::take(&mut furnace.items) {
                    self.spawn_block_drop(pos, stack);
                }
                for points in furnace.take_experience(&mut self.rng) {
                    self.spawn_experience(block_centre(pos), points);
                }
            }
            _ => {}
        }
    }

    /// A player breaks a block: the block goes, and in survival the tool
    /// wears and the loot drops if the tool was right for it. Returns false
    /// if the block stayed.
    pub(super) fn destroy_block(&mut self, index: usize, pos: BlockPos) -> bool {
        if !self.world.border().contains(pos) {
            return false;
        }
        if self.guest.is_some() && !self.guest_break(index, pos, self.world.block(pos), None) {
            return false;
        }
        let had_entity = self.guest.is_some() && self.world.block_entity(pos).is_some();
        let Some((state, removed)) = self.break_one(index, pos, true) else {
            return false;
        };
        if removed && self.guest.is_some() {
            self.guest_break(index, pos, state, Some(had_entity));
        }
        if removed && !self.after_break.is_empty() {
            let handlers = std::mem::take(&mut self.after_break);
            let mut action = ModBreak { game: self, index };
            let pos = native::BlockPos::new(pos.x, pos.y, pos.z);
            for handler in &handlers {
                handler.after_break(&mut action, pos, native::BlockState(state.0));
            }
            self.after_break = handlers;
        }
        true
    }

    fn break_one(
        &mut self,
        index: usize,
        pos: BlockPos,
        predicted: bool,
    ) -> Option<(BlockState, bool)> {
        let operator = self.is_builder(index);
        let Game {
            players,
            world,
            entities,
            rules,
            changes,
            ..
        } = self;
        let player = &players[index];
        if !player.can_break(world, pos) {
            return None;
        }
        let tool = player.inventory.main_hand().clone();
        let luck = player.luck();
        let actor = Actor {
            operator,
            ..player.actor()
        };
        // Breaking the block removes its block entity, so take it first to
        // drop what it holds, and put it back if the block stays.
        let metadata = world.block_entity(pos).and_then(|e| e.metadata()).cloned();
        let saved = loot::saved_block(world, pos);
        let block_entity = world.remove_block_entity(pos);
        let mut level = BlockWorld::new(world, rules, changes)
            .with_entities(super::Present { entities, players });
        let broke = block::player_break(&mut level, &actor, pos, predicted);
        let effects = std::mem::take(&mut level.effects);
        drop(level);
        let mut shulker = None;
        let mut hive_drop = None;
        match (broke, block_entity) {
            (Some((state, true)), data)
                if state.block() == glowberry_data::block::CREAKING_HEART.block() =>
            {
                self.break_heart(Some(index), pos, state, data.as_ref(), None);
            }
            (Some((state, true)), data) if tags::block::BEEHIVES.contains(state.block().0) => {
                let payload = match data {
                    Some(BlockEntityData::Hive(hive)) => hive.data,
                    _ => glowberry_nbt::Compound::new(),
                };
                hive_drop = self.break_hive(pos, state, index, &tool, payload);
            }
            (Some((_, true)), Some(BlockEntityData::Storage(storage)))
                if storage.kind == StorageKind::ShulkerBox =>
            {
                shulker = Some(storage);
            }
            (Some((state, true)), Some(data)) => {
                self.drop_removed_block_entity(pos, state, data);
            }
            (_, Some(data)) => self.world.set_block_entity(pos, data),
            (_, None) => {}
        }
        self.apply_effects(effects);
        if broke.is_none()
            && !operator
            && self.players[index].game_mode == GameMode::Creative
            && self.rules.needs_operator(self.world.block(pos))
        {
            // The client took it away, data and all.
            self.edit_blocks(|level| level.sync_block_entity(pos));
        }
        let (state, removed) = broke?;
        if removed && super::mobs::nether::piglin_guarded(state.block()) {
            self.anger_piglins_near_player(index, false);
        }
        if self.players[index].game_mode == GameMode::Creative {
            if let Some(stack) = hive_drop {
                self.spawn_block_drop(pos, stack);
            }
            if let Some(storage) = shulker
                && storage.items.iter().any(|item| !item.is_empty())
                && let Some(item) = glowberry_data::ItemId::from_name(state.block().name())
            {
                self.spawn_block_drop(pos, storage.pack_shulker(ItemStack::new(item, 1, None)));
            }
            return broke;
        }
        let tool_data = mining_tool(&tool, state);
        let correct =
            !state.data().needs_harvest_tool() || tool_data.as_ref().is_some_and(|t| t.correct);
        // Instant breaks count a use even when they cost no durability.
        if removed && tool_data.is_some() {
            self.players[index].statistics.used(tool.item());
        }
        self.damage_held_item(index, false, tool_data.map_or(0, |t| t.wear));
        if removed && correct {
            if !enchanting::list(&tool, false)
                .iter()
                .any(|e| tags::enchantment::PREVENTS_INFESTED_SPAWNS.contains(e.id as u32))
            {
                self.release_silverfish(pos, state);
            }
            self.players[index].statistics.add(
                glowberry_data::stat_type::MINED,
                state.block().0,
                1,
            );
            self.players[index].add_exhaustion(0.005);
            if !self
                .world
                .game_rules()
                .get_bool("minecraft:block_drops", true)
            {
                return broke;
            }
            if let Some(stack) = hive_drop {
                self.spawn_block_drop(pos, stack);
                return broke;
            }
            let stage = Stage::when(|| {
                let cast = Cast::around(&self.players, &self.entities);
                Stage {
                    block: saved.as_ref(),
                    ..Stage::new(cast.by(Who::Player(&self.players[index])))
                }
            });
            let drops = state.block().loot_owner().map_or_else(Vec::new, |id| {
                loot::block_sequence(&mut self.world, id, |world, rng| {
                    loot::block_drops(
                        &Breaking {
                            state,
                            pos,
                            tool: &tool,
                            metadata: metadata.as_ref(),
                            breaker: true,
                            luck,
                            explosion_radius: None,
                            block_at: &|at| world.block(at),
                            stage: stage.map(|stage| (world, stage)),
                        },
                        rng,
                    )
                })
            });
            for stack in drops {
                let stack = match &shulker {
                    Some(storage) if !loot::block_replaced(state) => storage.pack_shulker(stack),
                    _ => stack,
                };
                self.spawn_block_drop(pos, stack);
            }
            if let Some(xp) = self.rules.experience(state.block()) {
                let [least, most] = xp.range;
                let points = self.rng.between(least.into(), most.into());
                let points = if xp.affected_by_enchantments {
                    enchanting::modify(
                        &tool,
                        enchanting::ANY,
                        ValueKind::BlockExperience,
                        points as f32,
                        Living::Player(index).enchantment_context(self),
                        Some(&mut self.rng),
                    ) as i32
                } else {
                    points as i32
                };
                self.spawn_experience(block_centre(pos), points);
            }
        }
        broke
    }

    pub(super) fn damage_held_item(&mut self, index: usize, off_hand: bool, cost: u16) {
        let player = &self.players[index];
        if cost == 0 || player.game_mode == GameMode::Creative {
            return;
        }
        let slot = if off_hand {
            crate::inventory::OFF_HAND
        } else {
            36 + player.inventory.selected()
        };
        self.wear_equipment(index, slot, cost, if off_hand { 48 } else { 47 });
    }

    pub(super) fn wear_equipment(&mut self, index: usize, slot: usize, cost: u16, break_event: u8) {
        let tool = self.players[index].inventory.slot(slot).clone();
        let Some((damage, max)) = tool_damage(&tool) else {
            return;
        };
        let amount = enchanting::durability(&tool, cost, &mut self.rng);
        if amount == 0 {
            return;
        }
        self.trigger(
            index,
            "minecraft:item_durability_changed",
            super::advancements::Event {
                item: Some(&tool),
                ..Default::default()
            },
        );
        let damage = damage.saturating_add(amount);
        let player = &mut self.players[index];
        if damage >= max {
            player
                .statistics
                .add(glowberry_data::stat_type::BROKEN, tool.item().0, 1);
            player.inventory.set_slot(slot, ItemStack::EMPTY);
            // The break animation and sound, for everyone who can see them.
            let entity_id = player.entity_id;
            let body = encode(&play::EntityEvent {
                entity_id,
                event: break_event,
            });
            self.players.iter().for_each(|p| p.send_bytes(body.clone()));
        } else if let Some(kind) = ComponentType::from_name("minecraft:damage") {
            let worn = tool.with_component(kind, Some(Component::Integer(damage)));
            player.inventory.set_slot(slot, worn);
        }
    }

    /// Runs a block's effects: events and sounds to players, scheduled
    /// ticks, and loot from blocks that broke on their own.
    pub(super) fn apply_effects(&mut self, effects: impl IntoIterator<Item = block::Effect>) {
        self.apply_effects_with(effects, None);
    }

    /// Runs a block's effects while collecting item drops into `deferred`
    /// instead of spawning them immediately, keeping freshly broken block
    /// drops out of an ensuing wind charge burst.
    pub(super) fn apply_effects_deferring_drops(
        &mut self,
        effects: impl IntoIterator<Item = block::Effect>,
        deferred: &mut Vec<block::Effect>,
    ) {
        self.apply_effects_with(effects, Some(deferred));
    }

    fn apply_effects_with(
        &mut self,
        effects: impl IntoIterator<Item = block::Effect>,
        mut deferred_drops: Option<&mut Vec<block::Effect>>,
    ) {
        let mut rest = smallvec::SmallVec::<[block::Effect; 4]>::new();
        #[cfg(test)]
        let effects = effects.into_iter().enumerate();
        for effect in effects {
            #[cfg(test)]
            let (index, effect) = effect;
            #[cfg(test)]
            if let Some(trace) = &mut self.world.trace {
                use crate::world::Traced;
                let sent = match &effect {
                    block::Effect::Event { event, .. } => Some(Traced::Level(*event)),
                    block::Effect::Sound { sound, .. } => Some(Traced::Sound(*sound)),
                    block::Effect::NamedNote { pos, name } => {
                        Some(Traced::NamedNote(*pos, name.clone()))
                    }
                    _ => None,
                };
                if let Some(sent) = sent {
                    if let Some(slot) = trace
                        .iter_mut()
                        .rfind(|entry| matches!(entry, Traced::Queued(i) if *i == index))
                    {
                        *slot = sent;
                    } else {
                        trace.push(sent);
                    }
                }
            }
            if matches!(
                effect,
                block::Effect::DropItem { .. }
                    | block::Effect::CarvedDrop { .. }
                    | block::Effect::FaceDrop { .. }
                    | block::Effect::Drops { .. }
                    | block::Effect::EntityDrops { .. }
            ) && let Some(out) = deferred_drops.as_deref_mut()
            {
                out.push(effect);
                continue;
            }
            match effect {
                block::Effect::ScheduleTick { pos, block, delay } => {
                    self.world.schedule_block_tick(pos, block, delay);
                }
                block::Effect::ScheduleFluid { pos, fluid, delay } => {
                    self.world
                        .schedule_tick(Kind::Fluid, pos, fluid.0, delay, 0);
                }
                block::Effect::Shrieked(pos) => self.answer_shriek(pos),
                block::Effect::DropItem { pos, stack } => self.spawn_block_drop(pos, stack),
                block::Effect::CarvedDrop { pos, facing, stack } => {
                    let [dx, _, dz] = facing.step().map(f64::from);
                    let [x, _, z] = block_centre(pos);
                    let at = [x + dx * 0.65, f64::from(pos.y) + 0.1, z + dz * 0.65];
                    // Both horizontal components have positive jitter, even west and north.
                    let mut push = |dir: f64| dir * 0.05 + self.rng.next_f64() * 0.02;
                    let velocity = [push(dx), 0.05, push(dz)];
                    self.spawn_item(at, velocity, stack, 0, None);
                }
                block::Effect::FaceDrop { pos, facing, stack } => {
                    self.spawn_face_drop(pos, facing, stack);
                }
                block::Effect::LiftEntities { area } => {
                    for frame in self.entities.lift_above(&area) {
                        self.knock(frame, Blow::of(Force::Shove));
                    }
                    for player in &mut self.players {
                        if player.game_mode != GameMode::Spectator
                            && !player.vitals.is_dead()
                            && crate::entity::intersects(&area, &player.hitbox())
                        {
                            // Vanilla sends only the lift, preserving rotation and velocity.
                            const ALL_RELATIVE: i32 = 0x1ff;
                            let dy = area.max[1] - player.position[1];
                            player.send_teleport([0.0, dy, 0.0], [0.0; 2], ALL_RELATIVE);
                            player.position[1] = area.max[1];
                            player.moved = true;
                        }
                    }
                }
                block::Effect::Drops { pos, state } | block::Effect::EntityDrops { pos, state } => {
                    let breaker = matches!(effect, block::Effect::EntityDrops { .. });
                    if !self
                        .world
                        .game_rules()
                        .get_bool("minecraft:block_drops", true)
                    {
                        continue;
                    }
                    let drops = state.block().loot_owner().map_or_else(Vec::new, |id| {
                        loot::block_sequence(&mut self.world, id, |world, rng| {
                            loot::block_drops(
                                &Breaking {
                                    state,
                                    pos,
                                    tool: &ItemStack::EMPTY,
                                    metadata: None,
                                    breaker,
                                    luck: 0.0,
                                    explosion_radius: None,
                                    block_at: &|at| world.block(at),
                                    stage: Stage::block(world, None),
                                },
                                rng,
                            )
                        })
                    });
                    for stack in drops {
                        self.spawn_block_drop(pos, stack);
                    }
                }
                block::Effect::FallingBlock {
                    pos,
                    state,
                    damage_per_block,
                    block_entity,
                } => {
                    self.spawn_falling_block(pos, state, damage_per_block, block_entity);
                }
                block::Effect::PrimeTnt {
                    pos,
                    angle,
                    cause_id,
                } => self.prime_tnt(pos, crate::entity::tnt::FUSE, angle, cause_id),
                block::Effect::HarvestHive {
                    pos,
                    actor,
                    shear,
                    smoked,
                } => {
                    // Send the shearing sound before the bees play their exit sounds.
                    send_effects(&self.players, &mut self.rng, rest.drain(..));
                    let player = actor.and_then(|(id, hand)| {
                        self.players
                            .iter()
                            .position(|p| p.entity_id == id)
                            .map(|i| (i, hand))
                    });
                    if shear && let Some((index, hand)) = player {
                        self.damage_held_item(
                            index,
                            hand == glowberry_protocol::packets::block::Hand::Off,
                            1,
                        );
                    }
                    if !smoked {
                        self.disturb_hive(pos, player.map(|(index, _)| index));
                    }
                }
                block::Effect::Dispense { pos, facing, item } => self.dispense(pos, facing, item),
                block::Effect::Command { pos } => {
                    send_effects(&self.players, &mut self.rng, rest.drain(..));
                    self.run_command_block(pos);
                }
                block::Effect::Structure { pos } => {
                    send_effects(&self.players, &mut self.rng, rest.drain(..));
                    super::commands::structures::pulse(self, pos);
                }
                block::Effect::CopperGolem { pos } => self.build_copper_golem(pos),
                block::Effect::BuildWither { pos } => self.build_wither(pos),
                block::Effect::BuildDefender { pos } => self.build_defender(pos),
                block::Effect::Hatch {
                    pos,
                    young,
                    count,
                    yaw,
                } => self.hatch(pos, young, count, yaw),
                block::Effect::UseRespawnBlock { entity_id, pos } => {
                    if let Some(index) = self.players.iter().position(|p| p.entity_id == entity_id)
                    {
                        self.use_respawn_block(index, pos);
                    }
                }
                block::Effect::UseSign {
                    entity_id,
                    pos,
                    hand,
                } => {
                    if let Some(index) = self.players.iter().position(|p| p.entity_id == entity_id)
                    {
                        self.use_sign(index, pos, hand);
                    }
                }
                block::Effect::SwapShelves { entity_id, pos } => {
                    if let Some(player) = self.players.iter_mut().find(|p| p.entity_id == entity_id)
                    {
                        let mut level =
                            BlockWorld::new(&mut self.world, &self.rules, &mut self.changes);
                        block::display::swap(&mut level, pos, &mut player.inventory);
                        let effects = level.effects;
                        self.apply_effects(effects);
                    }
                }
                block::Effect::PutBook {
                    entity_id,
                    pos,
                    hand,
                } => {
                    if let Some(index) = self.players.iter().position(|p| p.entity_id == entity_id)
                    {
                        self.put_book(index, pos, hand);
                    }
                }
                block::Effect::OpenMenu { entity_id, pos } => {
                    if let Some(index) = self.players.iter().position(|p| p.entity_id == entity_id)
                    {
                        self.open_menu(index, pos);
                    }
                }
                block::Effect::CausedEvent {
                    entity_id,
                    pos,
                    event,
                } => {
                    let player = self.players.iter().find(|p| p.entity_id == entity_id);
                    let cause = player.map_or_else(Default::default, Player::cause);
                    let at = crate::world::vibrations::centre(pos);
                    self.world
                        .caused_event(&self.rules, event, at, false, cause);
                }
                block::Effect::AwardStat {
                    entity_id,
                    family,
                    id,
                } => {
                    if let Some(player) = self.players.iter_mut().find(|p| p.entity_id == entity_id)
                    {
                        player.statistics.add(family, id, 1);
                    }
                }
                block::Effect::EatCake { entity_id } => {
                    if let Some(player) = self.players.iter_mut().find(|p| p.entity_id == entity_id)
                    {
                        player
                            .statistics
                            .custom(glowberry_data::custom_stat::EAT_CAKE_SLICE);
                        player.vitals.eat(2, 0.4);
                    }
                }
                block::Effect::ChangeHeldItem {
                    entity_id,
                    hand,
                    change,
                } => {
                    if let Some(index) = self.players.iter().position(|p| p.entity_id == entity_id)
                    {
                        self.change_held_item(index, hand, change);
                    }
                }
                block::Effect::Event { except, mut event } if event.global => {
                    if self
                        .world
                        .game_rules()
                        .get_bool("minecraft:global_sound_events", true)
                    {
                        send_effects(&self.players, &mut self.rng, rest.drain(..));
                        self.send_global_level_event(event);
                    } else {
                        event.global = false;
                        rest.push(block::Effect::Event { except, event });
                    }
                }
                block::Effect::BlockEvent(ref event) => {
                    if event.kind == 1 && self.is_bell(event.pos) {
                        self.hear_bell(event.pos);
                    }
                    rest.push(effect);
                }
                other => rest.push(other),
            }
        }
        send_effects(&self.players, &mut self.rng, rest);
    }

    /// Vanilla runs scheduled block ticks, then fluid ticks, before entities.
    pub(super) fn run_scheduled_ticks(&mut self) {
        self.world.begin_block_ticks();
        loop {
            let mut level = blocks!(self);
            let pause = level.run_block_ticks();
            let effects = level.effects;
            self.apply_effects(effects);
            match pause {
                Some(block::redstone::TickPause::Thaw(pos, state)) => self.thaw_frost(pos, state),
                Some(block::redstone::TickPause::Interaction) => continue,
                None => break,
            }
        }
        let due = self.world.due_ticks(Kind::Fluid);
        if !due.is_empty() {
            let flows = self.world.flows();
            let mut level = blocks!(self);
            for (pos, id) in due {
                fluid::tick(&mut level, pos, id, flows);
            }
            let effects = level.effects;
            self.apply_effects(effects);
        }
    }

    /// Block events run after every scheduled and random tick, and before
    /// entities, as in vanilla. Pistons and note blocks act here.
    pub(super) fn run_block_events(&mut self) {
        let mut level = blocks!(self);
        level.run_block_events();
        let effects = level.effects;
        self.apply_effects(effects);
        self.world.handling_tick = false;
    }

    /// Movement's effect on falling and hunger. `from` is where the player
    /// was before the move.
    pub(super) fn moved(&mut self, index: usize, from: [f64; 3], was_on_ground: bool) {
        let player = &mut self.players[index];
        let to = player.position;
        let delta: [f64; 3] = std::array::from_fn(|i| to[i] - from[i]);
        let (in_water, cushioned) =
            player.move_contacts(&self.world, delta, self.shared.config.allow_flight.get());
        if was_on_ground && !player.on_ground && delta[1] > 0.0 {
            player.statistics.custom(glowberry_data::custom_stat::JUMP);
            // A jump.
            let cost = if player.sprinting { 0.2 } else { 0.05 };
            player.add_exhaustion(cost);
        }
        let horizontal = (delta[0] * delta[0] + delta[2] * delta[2]).sqrt();
        self.player_tread(index, from, was_on_ground, in_water, None);
        let player = &mut self.players[index];
        let centimetres = |d: f64| (d * 100.0).round() as i32;
        if player.motion.wet() {
            // Wading counts horizontal travel. A swimmer also pays for diving.
            let distance = if player.motion.swimming() || player.motion.submerged() {
                (horizontal * horizontal + delta[1] * delta[1]).sqrt()
            } else {
                horizontal
            };
            let cm = centimetres(distance);
            if cm > 0 {
                player.add_exhaustion(0.01 * cm as f32 * 0.01);
            }
        } else if player.sprinting && player.on_ground {
            let cm = centimetres(horizontal);
            if cm > 0 {
                player.add_exhaustion(0.1 * cm as f32 * 0.01);
            }
        }

        // A safe landing in water ends the drop without dealing damage.
        let water_landing = (in_water && player.vitals.fall_distance > 0.0)
            .then_some(player.vitals.fall_distance - delta[1].min(0.0));
        let slow_falling = player.effects.level("minecraft:slow_falling") > 0 && delta[1] <= 0.0;
        let levitating = player.effects.level("minecraft:levitation") > 0;
        // A bush cancels the distance before this move, even if the packet
        // also reports a landing. The move itself still counts.
        if player.flying
            || in_water
            || slow_falling
            || levitating
            || cushioned
            || (player.vitals.fall_distance > 0.0 && self.world.in_berry_bush(player.hitbox()))
        {
            player.vitals.fall_distance = 0.0;
        }
        if player.flying || in_water || slow_falling || levitating {
            player.wind_origin = None;
        }
        let landed = player.vitals.fall(
            delta[1],
            player.on_ground,
            in_water || slow_falling || levitating || cushioned,
        );
        // A wind jump only costs the height lost below the point of the burst.
        // Ground packets can still be in flight when the impulse goes out.
        let wind = player.wind_origin;
        let fall = landed.or(water_landing);
        let landed = if player.on_ground && (!was_on_ground || landed.is_some()) {
            let origin = player.wind_origin.take();
            landed.map(|d| match origin {
                Some(WindOrigin::Charge(y) | WindOrigin::Smash(y)) => d.min((y - to[1]).max(0.0)),
                None => d,
            })
        } else {
            landed
        };
        if let Some(distance) = landed
            && distance > 0.5
            && !player.flying
            && !player.vitals.is_dead()
            && player.game_mode != GameMode::Spectator
        {
            let bounds = player.hitbox();
            if distance >= 2.0 {
                player.statistics.add(
                    glowberry_data::stat_type::CUSTOM,
                    glowberry_data::custom_stat::FALL_ONE_CM,
                    (distance * 100.).round() as i32,
                );
            }
            self.land_on_block(bounds, distance, true);
            let feet = crate::entity::mob::block_at([to[0], to[1] - 0.000_001, to[2]]);
            self.tread_on_eggs(feet, Living::Player(index), true);
        }
        if let Some(height) = fall {
            let start = [to[0], to[1] + height, to[2]];
            self.trigger(
                index,
                "minecraft:fall_from_height",
                super::advancements::Event {
                    start: Some(start),
                    ..Default::default()
                },
            );
            if matches!(wind, Some(WindOrigin::Charge(_))) {
                self.trigger(
                    index,
                    "minecraft:fall_after_explosion",
                    super::advancements::Event {
                        start: Some(start),
                        entity: Some("minecraft:wind_charge"),
                        ..Default::default()
                    },
                );
            }
        }
        if let Some(distance) = landed {
            let [x, y, z] = to;
            let floor = self
                .world
                .block(crate::entity::mob::block_at([x, y - 0.2, z]));
            let rule = self.world.block_rules.landing(floor);
            // In the packet trace sneaking suppresses the bounce, but
            // neither player landing on slime takes damage.
            if rule.bounce_scale() > 0. {
                if !self.players[index].sneaking {
                    self.world.foot_event(
                        &self.rules,
                        glowberry_data::game_event::BOUNCE,
                        to,
                        from,
                        0.3,
                        false,
                    );
                }
                self.players[index].bounce(rule);
            }
            if rule != crate::block::LandingRule::Slime {
                let landing = vitals::Landing { distance, rule };
                let falls = [
                    "minecraft:entity.player.small_fall",
                    "minecraft:entity.player.big_fall",
                ];
                self.cushion(landing, to, falls, super::footsteps::PLAYER, Some(index));
                if let Some(damage) = self.hurt_from_landing(index, landing) {
                    self.player_crash(index, damage);
                }
            }
        }
        if crate::entity::mob::block_at(from) != crate::entity::mob::block_at(to) {
            self.player_frost(index);
        }
    }

    fn player_immune_to_falls(&self, index: usize) -> bool {
        tags::entity_type::FALL_DAMAGE_IMMUNE.contains(Living::Player(index).entity_type(self).0)
    }

    /// How much a landing hurt, if it did.
    pub(super) fn hurt_from_landing(
        &mut self,
        index: usize,
        landing: vitals::Landing,
    ) -> Option<f32> {
        let player = &self.players[index];
        let (kind, damage) = landing.damage(player.fall_care(), player.crouching());
        if player.may_fly() || damage <= 0. || self.player_immune_to_falls(index) {
            return None;
        }
        self.players[index].vitals.last_fall_distance = landing.distance;
        self.hurt(index, kind, damage);
        Some(damage)
    }

    pub(super) fn land_on_block(
        &mut self,
        bounds: glowberry_data::Aabb,
        distance: f64,
        player: bool,
    ) {
        let pos = BlockPos::new(
            ((bounds.min[0] + bounds.max[0]) * 0.5).floor() as i32,
            (bounds.min[1] - 0.000_001).floor() as i32,
            ((bounds.min[2] + bounds.max[2]) * 0.5).floor() as i32,
        );
        if let Some(landed) = self.rules.behaviour(self.world.block(pos)).landed
            && (player
                || self
                    .world
                    .game_rules()
                    .get_bool("minecraft:mob_griefing", true))
        {
            let volume = (0..3)
                .map(|axis| bounds.max[axis] - bounds.min[axis])
                .product();
            let mut level = blocks!(self);
            landed(&mut level, pos, distance, volume);
            let effects = level.effects;
            self.apply_effects(effects);
        }
    }

    /// Eggs give way under one step in a hundred and one landing in three.
    pub(super) fn tread_on_eggs(&mut self, pos: BlockPos, entity: Living, landed: bool) {
        let state = self.world.block(pos);
        if self.rules.behaviour(state).family
            != glowberry_block_updates::block::vanilla::Family::TurtleEgg
        {
            return;
        }
        let careful = match entity {
            Living::Player(index) => !landed && self.players[index].sneaking,
            Living::Mob(slot) => {
                let hooks = &self.entities.mob(slot).ty.hooks;
                hooks.spares_eggs
                    || (landed && hooks.raids_eggs)
                    || !self
                        .world
                        .game_rules()
                        .get_bool("minecraft:mob_griefing", true)
            }
            Living::Stand(_) => !self
                .world
                .game_rules()
                .get_bool("minecraft:mob_griefing", true),
        };
        if careful || self.world.rng.below(if landed { 3 } else { 100 }) != 0 {
            return;
        }
        let mut level = blocks!(self);
        block::trample_eggs(&mut level, pos, state);
        let effects = level.effects;
        self.apply_effects(effects);
    }

    pub(super) fn tick_player_footing(&mut self, index: usize) {
        let player = &self.players[index];
        if player.on_ground && player.game_mode != GameMode::Spectator && !player.vitals.is_dead() {
            self.step_on_block(player.position, Living::Player(index));
        }
    }

    pub(super) fn step_on_block(&mut self, at: [f64; 3], entity: Living) {
        let pos = BlockPos::new(
            at[0].floor() as i32,
            (at[1] - 0.000_001).floor() as i32,
            at[2].floor() as i32,
        );
        self.tread_on_eggs(pos, entity, false);
        let state = self.world.block(pos);
        if state.block() == glowberry_data::block::MAGMA_BLOCK.block()
            && !matches!(entity, Living::Player(i) if self.players[i].sneaking)
        {
            self.effect_damage(entity, DamageKind::HotFloor, 1.);
        }
        if let Living::Player(index) = entity
            && state.block() == glowberry_data::block::SCULK_SHRIEKER.block()
        {
            self.set_off_shrieker(pos, index);
        }
        let ice = state.block() == glowberry_data::block::BRITTLE_ICE.block();
        let reacts = if ice {
            match entity {
                Living::Player(index) => !self.spawn_protects(index, pos),
                Living::Mob(slot) => {
                    !tags::entity_type::DOES_NOT_BREAK_BRITTLE_ICE
                        .contains(self.entities.mob(slot).type_id.0)
                        && self
                            .world
                            .game_rules()
                            .get_bool("minecraft:mob_griefing", true)
                }
                Living::Stand(_) => {
                    !tags::entity_type::DOES_NOT_BREAK_BRITTLE_ICE
                        .contains(entity.entity_type(self).0)
                        && self
                            .world
                            .game_rules()
                            .get_bool("minecraft:mob_griefing", true)
                }
            }
        } else {
            self.rules.behaviour(state).family
                == glowberry_block_updates::block::vanilla::Family::Ore
                && state.get(glowberry_data::property::LIT) == Some(false)
                && !matches!(entity, Living::Player(index) if self.players[index].sneaking)
        };
        if reacts {
            let mut level = blocks!(self);
            if ice {
                crate::block::crack_ice(&mut level, pos);
            } else {
                block::interactions::light_ore(&mut level, pos, state);
            }
            let effects = level.effects;
            self.apply_effects(effects);
        }
    }

    /// Hurts a player, minding game mode and recent hits. Everyone near sees
    /// the hit, and a killing blow kills.
    pub(super) fn hurt(&mut self, index: usize, kind: DamageKind, amount: f32) {
        self.hurt_from(index, kind, amount, None);
    }

    pub(super) fn hurt_from(
        &mut self,
        index: usize,
        kind: DamageKind,
        amount: f32,
        attacker: Option<(i32, [f64; 3])>,
    ) -> bool {
        self.hurt_with_source(index, kind, amount, HitSource::melee(attacker))
    }

    pub(super) fn hurt_with_source(
        &mut self,
        index: usize,
        kind: DamageKind,
        amount: f32,
        attack: HitSource,
    ) -> bool {
        let rules = self.world.game_rules();
        if (kind.has(damage_tags::IS_FREEZING) && !rules.get_bool("minecraft:freeze_damage", true))
            || (kind.has(damage_tags::IS_FIRE) && !rules.get_bool("minecraft:fire_damage", true))
            || (kind.has(damage_tags::IS_DROWNING)
                && !rules.get_bool("minecraft:drowning_damage", true))
            || (kind.has(damage_tags::IS_FALL)
                && (!rules.get_bool("minecraft:fall_damage", true)
                    || self.player_immune_to_falls(index)))
        {
            return false;
        }
        let mob_source = attack
            .cause
            .and_then(|(id, _)| self.entities.by_id(id))
            .filter(|slot| slot.is_mob())
            .map(|slot| self.entities.mob(slot).type_id);
        let amount = if kind.scales(mob_source.is_some()) {
            super::mobs::mob_damage(amount, self.world.difficulty())
        } else {
            amount
        };
        let player = &self.players[index];
        let attacker = attack
            .cause
            .and_then(|(id, _)| self.players.iter().find(|p| p.entity_id == id));
        if attacker.is_some_and(|p| !self.pvp_allowed(p, player)) {
            return false;
        }
        if player.vitals.is_dead()
            || (amount <= 0.0 && kind != DamageKind::Thrown)
            || player.credits_pending
            || player.spawn_protection > 0
            || (player.changing_dimension && kind != DamageKind::EnderPearl)
            || (player.game_mode.is_invulnerable()
                && !kind.has(damage_tags::BYPASSES_INVULNERABILITY))
        {
            return false;
        }
        if kind.has(damage_tags::IS_FIRE) && player.effects.level("minecraft:fire_resistance") > 0 {
            return false;
        }
        let facing = attacker.map(Player::forward);
        let projectile = attack.melee_weapon.is_none()
            && matches!(kind, DamageKind::Arrow | DamageKind::Trident);
        let weapon = if projectile {
            attack
                .direct
                .and_then(|id| self.entities.by_id(id))
                .filter(|s| s.pool() == crate::entity::ARROWS)
                .map(|s| self.entities.arrow(s).weapon_stack().clone())
        } else if attack.melee_weapon.is_none() && attack.direct == attack.cause.map(|c| c.0) {
            attacker.map(|p| p.inventory.main_hand().clone())
        } else {
            None
        };
        let blocked = self.blocked(index, kind, amount, attack);
        self.players[index].statistics.damage(
            glowberry_data::custom_stat::DAMAGE_BLOCKED_BY_SHIELD,
            blocked,
        );
        let damage = |taken| super::advancements::Event {
            damage: Some(kind.registry_name()),
            source_id: attack.cause.map(|(id, _)| id),
            direct_id: attack.direct,
            blocked: blocked > 0.,
            dealt: amount,
            taken: Some(taken),
            ..Default::default()
        };
        if blocked > 0. && blocked == amount {
            if let Some(id) = attack.direct {
                self.ravager_blocked(id, index);
            }
            self.trigger(index, "minecraft:entity_hurt_player", damage(0.));
            return false;
        }
        let amount = amount - blocked;
        let player = &self.players[index];
        let resistance = player.effects.resistance(kind.registry_name());
        let previous_absorption = player.effects.absorption();
        let animate =
            player.vitals.invulnerable_ticks <= 10 || kind.has(damage_tags::BYPASSES_COOLDOWN);
        let helmet_slot = crate::inventory::ARMOUR.start;
        let helmet_hit =
            kind.has(damage_tags::DAMAGES_HELMET) && !player.inventory.slot(helmet_slot).is_empty();
        let mut defence = [0.0; 2];
        let mut protection = 0.0;
        let context = EnchantContext {
            target: Some("minecraft:player"),
            attacker: facing.map(|_| "minecraft:player"),
            direct: if projectile {
                Some(kind.registry_name())
            } else {
                facing.map(|_| "minecraft:player")
            },
            damage: Some(kind.registry_name()),
            ..Living::Player(index).enchantment_context(self)
        };
        let uses_effects = !kind.has(damage_tags::BYPASSES_EFFECTS)
            && !kind.has(damage_tags::BYPASSES_ENCHANTMENTS);
        for slot in crate::inventory::ARMOUR {
            let stack = player.inventory.slot(slot);
            let mask = enchanting::armour_mask(slot);
            if enchanting::immune(stack, mask, context) {
                return false;
            }
            if !kind.has(damage_tags::BYPASSES_ARMOR) {
                // Equipment attributes change on the player tick. Durability
                // and enchantments use the stack currently in the slot.
                let equipped = if facing.is_some() {
                    &player.sent_equipment[10 - slot]
                } else {
                    stack
                };
                let [points, toughness] = super::mobs::armour(equipped, 12 - slot as i32);
                defence[0] += points;
                defence[1] += toughness;
            }
            if uses_effects {
                protection = enchanting::modify(
                    stack,
                    mask,
                    ValueKind::Protection,
                    protection,
                    context,
                    None,
                );
            }
        }
        for (value, name) in defence
            .iter_mut()
            .zip(["minecraft:armor", "minecraft:armor_toughness"])
        {
            if !kind.has(damage_tags::BYPASSES_ARMOR) {
                *value = player.combat_attribute(name, || f64::from(*value)) as f32;
            }
        }
        // Immunity prevents waking, but the cooldown on a previous hit does not.
        self.wake_player(index);
        let player = &mut self.players[index];
        let previous_health = player.vitals.health;
        let [max_health, max_absorption] = [player.max_health(), player.max_absorption()];
        let mut resisted = 0.;
        let mut health_damage = 0.;
        let Some(taken) = player.vitals.hurt(kind, amount, max_health, |hit| {
            let hit = if helmet_hit { hit * 0.75 } else { hit };
            let mut armour = vitals::armour_fraction(hit, defence[0], defence[1]);
            if armour > 0.0
                && let Some(weapon) = weapon.as_ref().or(attack.melee_weapon)
            {
                armour = enchanting::modify(
                    weapon,
                    enchanting::MAIN,
                    ValueKind::ArmourEffectiveness,
                    armour,
                    context,
                    None,
                );
            }
            let after_armour = hit * (1.0 - armour.clamp(0.0, 1.0));
            resisted = after_armour * (1.0 - resistance);
            let damage = after_armour * (1.0 - protection.clamp(0.0, 20.0) / 25.0) * resistance;
            health_damage = player.effects.absorb(damage, max_absorption);
            health_damage
        }) else {
            return false;
        };
        let absorbed = previous_absorption - player.effects.absorption();
        player
            .statistics
            .damage(glowberry_data::custom_stat::DAMAGE_ABSORBED, absorbed);
        player
            .statistics
            .damage(glowberry_data::custom_stat::DAMAGE_RESISTED, resisted);
        if player.vitals.health < previous_health {
            player.record_hit(facing.is_some() || mob_source.is_some());
            self.world.caused_event(
                &self.rules,
                glowberry_data::game_event::ENTITY_DAMAGE,
                player.position,
                false,
                player.cause(),
            );
            player
                .statistics
                .damage(glowberry_data::custom_stat::DAMAGE_TAKEN, health_damage);
            player.add_exhaustion(kind.exhaustion());
        }
        if (facing.is_some() || mob_source.is_some())
            && let Some((id, _)) = attack.cause
        {
            player.combat.last_attacker = id;
            player.combat.attacker_type = mob_source
                .unwrap_or_else(|| EntityTypeId::from_name("minecraft:player").unwrap())
                .0;
            player.combat.credit = 100;
        }
        let mut motion = player.motion.velocity();
        let mut launch = false;
        let scale = player.knockback_scale();
        if animate && blocked == 0. {
            let source_type = kind.id();
            let body = encode(&play::DamageEvent {
                entity_id: player.entity_id,
                source_type,
                source_cause_id: attack.cause.map(|(id, _)| id),
                source_direct_id: attack.direct,
                source_position: attack.position,
            });
            self.players.iter().for_each(|p| p.send_bytes(body.clone()));
        }
        if blocked == 0. {
            self.infested_hit(Living::Player(index));
        }
        let protected =
            self.players[index].vitals.is_dead() && self.protect_death(Living::Player(index), kind);
        if animate {
            let player = &self.players[index];
            if !kind.has(damage_tags::NO_KNOCKBACK)
                && let Some(pos) = attack.origin()
            {
                let [mut dx, mut dz] = attack
                    .direction
                    .unwrap_or([player.position[0] - pos[0], player.position[2] - pos[2]]);
                while dx * dx + dz * dz < 1.0e-5 {
                    dx = (self.rng.next_f64() - self.rng.next_f64()) * 0.01;
                    dz = (self.rng.next_f64() - self.rng.next_f64()) * 0.01;
                }
                let strength = f64::from(0.4_f32) * scale;
                // The horizontal impulse is the same for a quarter and a
                // half block. Only the damage and wear follow the fraction.
                let horizontal = if blocked > 0. { 0.15 * scale } else { strength };
                // Full resistance still queues an echo of the unchanged speed.
                launch = true;
                if scale > 0. {
                    motion[0] = motion[0] * 0.5 + dx * horizontal / dx.hypot(dz);
                    motion[2] = motion[2] * 0.5 + dz * horizontal / dx.hypot(dz);
                    if player.on_ground {
                        motion[1] = (motion[1] * 0.5 + strength).min(0.4);
                    }
                }
                if blocked == 0. {
                    player.send(&play::HurtAnimation {
                        entity_id: player.entity_id,
                        yaw: (-dz).atan2(-dx).to_degrees() as f32 - player.yaw,
                    });
                }
            }
            if !protected && blocked == 0. {
                let sound = if player.vitals.is_dead() {
                    "minecraft:entity.player.death"
                } else {
                    kind.player_hurt_sound()
                };
                let pos = player.position;
                self.combat_sound_except(index, sound);
                if kind == DamageKind::Thorns {
                    self.entity_sound_from("minecraft:enchant.thorns.hit", pos, 1., 1., 7);
                }
            }
        }
        let thrust = attack.thrust.or(facing).or_else(|| {
            let slot = self.entities.by_id(attack.cause?.0)?;
            let yaw = f64::from(self.entities.rotation(slot)[0]).to_radians();
            Some([-yaw.sin(), yaw.cos()])
        });
        if let Some([x, z]) = thrust
            && attack.melee_knockback > 0.0
            && scale > 0.0
        {
            launch = true;
            let extra = attack.melee_knockback * scale;
            motion[0] = motion[0] * 0.5 + x * extra;
            motion[2] = motion[2] * 0.5 + z * extra;
            if self.players[index].on_ground {
                motion[1] = (motion[1] * 0.5 + extra).min(0.4);
            }
        }
        self.trigger(index, "minecraft:entity_hurt_player", damage(taken));
        if helmet_hit {
            self.wear_equipment(index, helmet_slot, ((amount / 4.0) as u16).max(1), 49);
        }
        if taken > 0.0 && !kind.has(damage_tags::BYPASSES_ARMOR) {
            let wear = if helmet_hit { taken * 0.75 } else { taken };
            let wear = (wear / 4.0).max(1.0) as u16;
            for (slot, event) in crate::inventory::ARMOUR.zip([49, 50, 51, 52]) {
                let stack = self.players[index].inventory.slot(slot);
                if crate::inventory::armour_slot(stack) == Some(slot)
                    && crate::inventory::equipment::player_wearable(stack)
                        .is_some_and(|w| w.damage_on_hurt)
                {
                    self.wear_equipment(index, slot, wear, event);
                }
            }
        }
        if self.players[index].effects.absorption() != previous_absorption {
            self.sync_player_effect_data(index);
        }
        if let Some((id, _)) = attack.cause
            && kind != DamageKind::Thorns
            && (attack.melee_weapon.is_none() || facing.is_none())
        {
            self.player_thorns(index, id);
        }
        if let Some((id, _)) = attack.cause
            && let Some(source) = self.players.iter().position(|p| p.entity_id == id)
        {
            self.players[source]
                .statistics
                .mitigated(absorbed, resisted);
            if self.players[index].vitals.is_dead() && !self.world.board().teams.is_empty() {
                self.team_kill(source, &self.players[index].name.clone());
            }
            self.attack_criteria(
                source,
                super::advancements::Victim::Player(index),
                kind.registry_name(),
                attack.direct,
                amount,
                self.players[index].vitals.is_dead(),
            );
        }
        if health_damage > 0. {
            self.release_parrots(index);
        }
        let index = if self.players[index].vitals.is_dead() {
            let player = &mut self.players[index];
            if player.combat.credit > 0 {
                player.statistics.add(
                    glowberry_data::stat_type::KILLED_BY,
                    player.combat.attacker_type,
                    1,
                );
            }
            if attack.cause.is_some() {
                self.trigger(index, "minecraft:entity_killed_player", damage(taken));
            }
            // An arrow kill names what the shooter holds now, not the bow.
            let named = (!matches!(
                kind,
                DamageKind::Arrow | DamageKind::Trident | DamageKind::Fireworks
            ))
            .then_some(weapon.as_ref().or(attack.melee_weapon))
            .flatten();
            let Some(index) = self.die(
                index,
                attack.cause.map(|(id, _)| id),
                named,
                attack.direct.is_some(),
            ) else {
                return true;
            };
            index
        } else {
            index
        };
        let player = &mut self.players[index];
        if attack.direct_melee {
            // A successful hit during immunity can deal excess damage without
            // launching the victim again. Full resistance still echoes motion.
            if animate || launch {
                player.send(&play::SetEntityMotion {
                    entity_id: player.entity_id,
                    velocity: motion,
                });
                // The direct launch consumes any earlier tracked hit this tick.
                player.clear_hit_motion();
                if launch && scale > 0. {
                    player.peer_impulse(false);
                }
            }
        } else if launch || attack.push != [0.; 3] {
            player.motion.velocity = std::array::from_fn(|i| (motion[i] + attack.push[i]) as f32);
            player.mark_hit_motion();
        }
        true
    }

    /// `/kill`: enough damage to kill anyone, creative players included.
    pub(crate) fn kill(&mut self, index: usize) {
        self.hurt(index, DamageKind::GenericKill, f32::MAX);
    }

    /// A spectator has nothing to drop, whatever the game rule says.
    fn keeps_inventory(&self, index: usize) -> bool {
        self.players[index].game_mode == GameMode::Spectator
            || self
                .world
                .game_rules()
                .get_bool("minecraft:keep_inventory", false)
    }

    fn dropped_experience(&self, index: usize) -> i32 {
        if self.keeps_inventory(index) {
            return 0;
        }
        let level = self.players[index].experience.level;
        level.saturating_mul(7).min(100)
    }

    /// Send the death screen and the announcement before dropping the inventory.
    /// `shot` is whether there is something that hit them to name.
    fn die(
        &mut self,
        index: usize,
        attacker: Option<i32>,
        weapon: Option<&ItemStack>,
        shot: bool,
    ) -> Option<usize> {
        self.players[index].controls.stop_driving();
        self.release_camera(index);
        self.world.caused_event(
            &self.rules,
            glowberry_data::game_event::ENTITY_DIE,
            self.players[index].position,
            false,
            self.players[index].cause(),
        );
        let fed = self.feed_catalyst(self.players[index].position, |game| {
            game.dropped_experience(index)
        });
        let stats = &mut self.players[index].statistics;
        stats.custom(glowberry_data::custom_stat::DEATHS);
        stats.reset(glowberry_data::custom_stat::TIME_SINCE_DEATH);
        stats.reset(glowberry_data::custom_stat::TIME_SINCE_REST);
        self.players[index].record_death(self.world.dimension());
        self.company_felled(index);
        self.release_leads(self.players[index].entity_id);
        self.cut_line(index);
        let index = if self.guest.is_some() {
            let conn = self.players[index].conn;
            self.guest_player_death(conn);
            self.players.iter().position(|p| p.conn == conn)?
        } else {
            index
        };
        if self
            .world
            .game_rules()
            .get_bool("minecraft:ender_pearls_vanish_on_death", true)
        {
            self.discard_pearls(self.players[index].uuid.as_u128());
        }
        let player = &self.players[index];
        let kind = player.vitals.last_damage.unwrap_or(DamageKind::OutOfWorld);
        let (message_id, variant) = kind.death_message();
        let name = super::commands::display_name(self.world.board(), player);
        let killer = attacker.or_else(|| {
            (player.combat.credit > 0 && kind != DamageKind::GenericKill)
                .then_some(player.combat.last_attacker)
        });
        let attacker_player = killer.and_then(|id| self.players.iter().find(|p| p.entity_id == id));
        let mob = killer
            .and_then(|id| self.entities.by_id(id))
            .filter(|slot| slot.is_mob());
        let assisted = attacker.is_none() && killer.is_some();
        let long_fall =
            variant == DeathMessage::FallVariants && player.vitals.last_fall_distance > 5.0;
        let name_weapon = !assisted || long_fall;
        let key = if long_fall {
            if assisted {
                "death.fell.assist".to_owned()
            } else {
                "death.fell.accident.generic".to_owned()
            }
        } else if assisted && variant != DeathMessage::IntentionalGameDesign {
            format!("death.attack.{message_id}.player")
        } else {
            format!("death.attack.{message_id}")
        };
        let show = self
            .world
            .game_rules()
            .get_bool("minecraft:show_death_messages", true);
        let message = if !show {
            Text::default()
        } else if variant == DeathMessage::IntentionalGameDesign {
            Text::translate(
                format!("{key}.message"),
                [
                    name.into(),
                    Text::translate(
                        "chat.square_brackets",
                        [Text::translate(format!("{key}.link"), []).into()],
                    )
                    .into(),
                ],
            )
        } else if let Some(slot) = mob {
            let mob = self.entities.mob(slot);
            attributed_death(
                key,
                name,
                super::commands::entity_display_name(self.world.board(), &self.entities, slot),
                name_weapon.then_some(weapon.unwrap_or(&mob.equipment("mainhand"))),
            )
        } else if let Some(killer) = attacker_player {
            attributed_death(
                key,
                name,
                super::commands::display_name(self.world.board(), killer),
                name_weapon.then(|| weapon.unwrap_or_else(|| killer.inventory.main_hand())),
            )
        } else if assisted {
            // The credited attacker may have despawned or disconnected.
            let translation = self
                .world
                .mob_registry()
                .get(EntityTypeId(player.combat.attacker_type))
                .map_or("entity.minecraft.player", |ty| ty.translation());
            attributed_death(key, name, Text::translate(translation, []), None)
        } else if kind == DamageKind::Arrow && shot {
            Text::translate(
                key,
                [
                    name.into(),
                    Text::translate("entity.minecraft.arrow", []).into(),
                ],
            )
        } else {
            Text::translate(key, [name.into()])
        };
        player.send(&play::PlayerCombatKill {
            player_id: player.entity_id,
            message: &message,
        });
        if show {
            let body = glowberry_protocol::encode(&play::SystemChat {
                text: &message,
                overlay: false,
            });
            let team = self.world.board().team(&player.name);
            if team
                .and_then(|t| t.data.str("DeathMessageVisibility"))
                .is_none_or(|v| v == "always")
            {
                super::commands::log_message(&message);
            }
            for viewer in self.all_players() {
                let visible = team.is_none_or(|t| match t.data.str("DeathMessageVisibility") {
                    Some("never") => false,
                    Some("hideForOwnTeam") => !self.world.board().in_team(&viewer.name, t),
                    Some("hideForOtherTeams") => self.world.board().in_team(&viewer.name, t),
                    _ => true,
                });
                if visible {
                    viewer.send_bytes(body.clone())
                }
            }
        }
        let position = player.position;
        self.mob_kill_hook(mob, position);
        let keep_inventory = self.keeps_inventory(index);
        if fed.is_none() {
            self.spawn_experience(position, self.dropped_experience(index));
        }
        if !keep_inventory {
            self.players[index].experience = Default::default();
        }
        self.cancel_bow(index);
        let player = &mut self.players[index];
        player.extinguish();
        player.motion.set_flames(false);
        player.arrows_stuck = 0;
        player.arrow_decay = 0;
        let entity_id = player.entity_id;
        let mut items = if keep_inventory {
            Vec::new()
        } else {
            player.inventory.take_all()
        };
        let closed_storage = player.open_container.take().map(|container| {
            let info = container.release(&mut self.world);
            if keep_inventory {
                container.close(&mut player.inventory, false, &mut Player::sink(&player.out));
            } else {
                items.extend(container.take_all_leftovers());
            }
            info
        });
        player.digging.active = false;
        if player.game_mode != GameMode::Spectator
            && let Some(Some((kind, primary, secondary))) = closed_storage
        {
            self.change_viewers(kind, primary, secondary, false);
        }
        let body = encode(&play::EntityEvent {
            entity_id,
            event: 3,
        });
        self.players.iter().for_each(|p| p.send_bytes(body.clone()));
        self.players[index].end_combat();
        for stack in items {
            if !enchanting::enabled(
                &stack,
                enchanting::ANY,
                glowberry_data::enchantments::Action::Vanishing,
            ) {
                self.drop_from_player(index, stack, true);
            }
        }
        self.throw_from_inventory(index);
        Some(index)
    }

    /// Only reset inventory tracking and vitals once the destination is ready.
    pub(super) fn finish_respawn(
        &mut self,
        index: usize,
        dimension: Dimension,
        spawn: [f64; 3],
        rotation: [f32; 2],
    ) {
        self.players[index].camera = None;
        // A fast respawn can remove the old body before its twentieth tick.
        let hardcore_death = self.world.hardcore() && self.players[index].vitals.is_dead();
        if self.players[index].vitals.is_dead() {
            self.unseat_body(index);
            self.release_effects(Living::Player(index));
            self.players[index].sneaking = false;
            self.players[index].sprinting = false;
            self.players[index].motion.reset_for_respawn();
            self.players[index].projectile_fire = Player::FRESH_FIRE;
            self.players[index].age = 0;
            self.players[index].boots_changed = true;
        }
        let arrived = self.dimension() != dimension;
        let index = if arrived {
            let player = self.take_player(index, dimension);
            // A respawn changes the client's dimension before its overlays.
            self.players.push(player);
            self.refresh_debug_events();
            self.players.len() - 1
        } else {
            self.unpair_player(index);
            self.reset_debug_view(self.players[index].conn);
            index
        };
        let spawn_info = self.spawn_info(index);
        self.players[index].send(&play::Respawn {
            spawn: spawn_info,
            data_to_keep: 0,
        });
        if arrived && self.players[index].game_mode != GameMode::Spectator {
            self.sleep_progress(false);
        }
        let player = &mut self.players[index];
        player.send(&play::ChangeDifficulty {
            difficulty: self.world.difficulty() as u8,
            locked: self.world.difficulty_locked(),
        });
        player.vitals = Vitals::default();
        player.death_ticks = 0;
        player.combat = Default::default();
        player.wind_origin = None;
        player.cooldowns = Default::default();
        player.stance = Stance::Standing;
        player.effects = crate::effects::Effects::default();
        player.respawn_attributes();
        player.vitals.health = player.max_health();
        player.frozen_ticks = 0;
        player.air = 300;
        player.sent_vitals = None;
        player.spawn_protection = 60;
        player.changing_dimension = false;
        player.digging = Digging::default();
        player.tracking.clear();
        player.remove_untracked_bars();
        player.send(&player.abilities());
        player.send_respawn_attributes();
        player.sync_experience();
        player.orb_delay = 0;
        player.send(&SetHeldSlot(player.inventory.selected() as i32));
        let Player { inventory, out, .. } = player;
        inventory.send_all(&mut Player::sink(out));
        // Respawn resets the client's view even in the same dimension.
        let center = ChunkPos::containing(spawn[0], spawn[2]);
        let view = View {
            center,
            ..player.view
        };
        player.view = view;
        player.send(&play::SetChunkCacheCenter {
            x: center.x,
            z: center.z,
        });
        player.chunks = ChunkSender::new(view);
        player.request_area = true;
        self.teleport_player(index, spawn, rotation, [false; 5]);
        let player = &self.players[index];
        self.send_level_info(player);
        if let Some(data) = player.pairing_data() {
            player.send_bytes(data);
        }
        self.views_changed = true;
        if hardcore_death {
            self.refresh_player_areas();
            self.set_game_mode(index, GameMode::Spectator);
            self.world.set_game_rule(
                glowberry_anvil::gamerules::find_rule("spectators_generate_chunks").unwrap(),
                glowberry_anvil::RuleValue::Bool(false),
            );
        }
    }

    /// Players count down their damage cooldown before checking their eyes.
    pub(super) fn tick_player_suffocation(&mut self, index: usize) {
        let player = &mut self.players[index];
        player.spawn_protection = player.spawn_protection.saturating_sub(1);
        player.vitals.tick();
        let [x, y, z] = player.position;
        if !player.vitals.is_dead()
            && player.sleep.bed.is_none()
            && !player.game_mode.is_invulnerable()
            && physics::eyes_in_wall(&self.world, [x, y + f64::from(player.eye_height()), z], 0.6)
        {
            self.hurt(index, DamageKind::InWall, 1.0);
        } else if !player.vitals.is_dead() && !player.game_mode.is_invulnerable() {
            let border = self.world.border();
            let excess = -border.distance(x, z) - border.buffer;
            if excess > 0. && border.damage > 0. {
                self.hurt(
                    index,
                    DamageKind::OutsideBorder,
                    (excess * border.damage).floor().max(1.) as f32,
                );
            }
        }
    }

    /// The void, hunger and healing for one player.
    pub(super) fn tick_vitals(&mut self, index: usize) {
        let player = &mut self.players[index];
        if player.position[1] < f64::from(self.world.min_y() - 64) {
            self.hurt(index, DamageKind::OutOfWorld, 4.0);
        }
        let difficulty = self.world.difficulty();
        let player = &mut self.players[index];
        if player.vitals.is_dead() {
            return;
        }
        let max_health = player.max_health();
        let natural_regeneration = self
            .world
            .game_rules()
            .get_bool("minecraft:natural_health_regeneration", true);
        if let Some(damage) = player
            .vitals
            .tick_food(difficulty, natural_regeneration, max_health)
        {
            self.hurt(index, DamageKind::Starve, damage);
        }
    }

    fn spawn_face_drop(&mut self, pos: BlockPos, facing: Direction, stack: ItemStack) {
        let mut at = block_centre(pos);
        let mut velocity = [0.; 3];
        for (axis, step) in facing.step().into_iter().enumerate() {
            if step != 0 {
                // Clear the face by half the item width.
                at[axis] += f64::from(step) * 0.625;
                velocity[axis] = f64::from(step) * 0.1 + if axis == 1 { 0.1 } else { 0. };
            } else {
                at[axis] += self.rng.between_f64(-0.25, 0.25);
                velocity[axis] = self.rng.between_f64(if axis == 1 { 0. } else { -0.1 }, 0.1);
            }
        }
        at[1] -= 0.125;
        self.spawn_item(at, velocity, stack, BLOCK_DROP_DELAY, None);
    }

    /// Spawns a block's drop at a random spot inside the block.
    pub(super) fn spawn_block_drop(&mut self, pos: BlockPos, stack: ItemStack) {
        if stack.is_empty() {
            return;
        }
        let rng = &mut self.rng;
        let half = 0.25;
        let mut jitter =
            |base: i32, extra: f64| f64::from(base) + 0.5 + rng.between_f64(-half, half) + extra;
        let x = jitter(pos.x, 0.0);
        let y = jitter(pos.y, -0.125);
        let z = jitter(pos.z, 0.0);
        let vel = [
            self.rng.next_f64() * 0.2 - 0.1,
            0.2,
            self.rng.next_f64() * 0.2 - 0.1,
        ];
        self.spawn_item([x, y, z], vel, stack, BLOCK_DROP_DELAY, None);
    }
}

pub(super) fn block_centre(pos: BlockPos) -> [f64; 3] {
    [pos.x, pos.y, pos.z].map(|v| f64::from(v) + 0.5)
}

impl Player {
    /// Hunger from effort. Creative and spectator players don't tire.
    pub(super) fn add_exhaustion(&mut self, amount: f32) {
        if !self.game_mode.is_invulnerable() {
            self.vitals.add_exhaustion(amount);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::entity_chunks::tests::{TestWorld, join_probe, load, open_game};
    use glowberry_anvil::gamerules::{RuleValue, find_rule};
    use glowberry_data::block;
    use uuid::Uuid;

    #[test]
    fn mining_matches_vanilla() {
        let world = TestWorld(std::env::temp_dir().join(Uuid::new_v4().to_string()));
        let mut game = open_game(&world.0);
        load(&mut game, ChunkPos { x: 0, z: 0 });
        let _packets = join_probe(&mut game, [8.5, 81., 7.5]);
        game.set_game_mode(0, GameMode::Survival);
        game.rng = crate::rng::Rng::seeded(42);
        let pos = BlockPos::new(8, 80, 8);
        let mut gives_xp = |state, silk| {
            let pick = if silk {
                r#"diamond_pickaxe[enchantments={"minecraft:silk_touch":1}]"#
            } else {
                "diamond_pickaxe"
            };
            let tool = crate::game::commands::probe_item(pick);
            // Some ores roll zero. Keep the same number of attempts as the probe.
            (0..64).any(|_| {
                game.entities.remove_where(|_, _| true);
                game.world.set_block(pos, state);
                game.players[0]
                    .inventory
                    .set_slot(crate::inventory::HOTBAR.start, tool.clone());
                assert!(game.destroy_block(0, pos));
                game.entities.orb_slots().next().is_some()
            })
        };
        let shears = loot::farm_stack("shears", 1);
        assert_eq!(mining_wear(&shears, block::TORCH), 1);
        assert_eq!(mining_wear(&shears, block::FIRE), 0);
        assert!(gives_xp(block::SPAWNER, true));
        assert!(!gives_xp(block::SCULK, true));
        let Ok(dir) = std::env::var("GLOWBERRY_VANILLA_DUMP") else {
            return;
        };
        let trace = std::fs::read_to_string(std::path::Path::new(&dir).join("mining.txt")).unwrap();
        for line in trace.lines() {
            let mut fields = line.split_whitespace();
            let action = fields.next().unwrap();
            let id = glowberry_data::BlockId::from_name(fields.next().unwrap()).unwrap();
            if action == "wear" {
                assert_eq!(
                    mining_wear(&shears, id.default_state()),
                    fields.next().unwrap().parse::<u16>().unwrap(),
                    "{line}"
                );
            } else if action == "xp" {
                let silk = fields.next() == Some("true");
                let drops = gives_xp(id.default_state(), silk);
                assert_eq!(drops, fields.next() == Some("true"), "{line}");
            }
        }
    }

    #[test]
    fn soft_blocks_cushion_falls() {
        let rules = crate::block::Rules::vanilla();
        let damage = |floor, crouching| {
            vitals::Landing {
                distance: 10.,
                rule: rules.landing(floor),
            }
            .damage([vitals::SAFE_FALL_DISTANCE, 1.], crouching)
            .1
        };
        assert_eq!(damage(block::HAY_BLOCK, false), 1.);
        assert_eq!(damage(block::SLIME_BLOCK, false), 0.);
        assert_eq!(damage(block::SLIME_BLOCK, true), 7.);
        assert_eq!(damage(block::RED_BED, false), 2.);
        assert_eq!(damage(block::STONE, false), 7.);
    }

    #[test]
    fn disabling_natural_regeneration_resets_the_healing_timer() {
        let dir =
            TestWorld(std::env::temp_dir().join(format!("glowberry-hunger-{}", Uuid::new_v4())));
        let mut game = open_game(&dir.0);
        load(&mut game, ChunkPos { x: 0, z: 0 });
        join_probe(&mut game, [8.5, -60.0, 8.5]);
        let rule = find_rule("natural_health_regeneration").unwrap();

        for (food, saturation, period, healed) in [(20, 5.0, 10, 5.0 / 6.0), (18, 0.0, 80, 1.0)] {
            game.players[0].vitals = Vitals {
                health: 10.0,
                food,
                saturation,
                food_timer: period - 1,
                ..Vitals::default()
            };
            assert!(game.world.set_game_rule(rule, RuleValue::Bool(false)));
            game.tick_vitals(0);
            assert_eq!(game.players[0].vitals.health, 10.0);
            assert_eq!(game.players[0].vitals.exhaustion, 0.0);

            assert!(game.world.set_game_rule(rule, RuleValue::Bool(true)));
            for _ in 1..period {
                game.tick_vitals(0);
            }
            assert_eq!(game.players[0].vitals.health, 10.0);
            game.tick_vitals(0);
            assert_eq!(game.players[0].vitals.health, 10.0 + healed);
        }
        game.world.shutdown();
    }
}

#[cfg(test)]
mod suffocation_tests;
