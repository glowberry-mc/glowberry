//! Advancement events run on the game thread. A completion applies its
//! rewards immediately. Only the client view is batched until the tick.

mod predicates;
#[cfg(test)]
mod tests;

use super::{Game, Player, commands};
use crate::advancements::{Bits, Date, Saved};
use crate::game::tables::{self, Cast, Stage, Who};
use glowberry_data::{ItemId, advancements as tree, recipe_book::book_recipe_at};
use glowberry_protocol::{
    Text, encode,
    packets::advancements::{Display, SelectAdvancementsTab, UpdateAdvancements},
};
pub(super) use predicates::{Event, block, in_sight, properties};
use smallvec::SmallVec;

#[derive(Clone, Copy)]
pub(super) enum Victim {
    Player(usize),
    Entity(crate::entity::Slot),
}

pub(super) struct Progress {
    #[cfg(test)]
    pub filled_bucket: bool,
    pub saved: Saved,
    complete: Bits,
    visible: Bits,
    changed: Vec<u16>,
    /// A reload means the client needs all of it again.
    pub resend: bool,
    tab: Option<u16>,
    slots: [(ItemId, u8); 41],
    age: u32,
    pub nether_entry: Option<[f64; 3]>,
    lava_start: Option<[f64; 3]>,
    levitating: Option<[f64; 3]>,
}

impl Progress {
    pub fn load(saved: Saved, data: Option<&glowberry_nbt::Compound>) -> Self {
        use glowberry_nbt::Tag::Double;
        let mut progress = Self::new(saved);
        if let Some([Double(x), Double(y), Double(z)]) =
            data.and_then(|d| d.list("entered_nether_pos"))
        {
            progress.nether_entry = Some([*x, *y, *z]);
        }
        progress
    }

    pub fn save_entry(&self, data: &mut glowberry_nbt::Compound) {
        if let Some(pos) = self.nether_entry {
            data.insert(
                "entered_nether_pos",
                pos.map(glowberry_nbt::Tag::Double).to_vec(),
            );
        } else {
            data.remove("entered_nether_pos");
        }
    }

    /// Progress may have been read before the reload that is now in use.
    pub fn new(mut saved: Saved) -> Self {
        saved.renumber();
        let complete = Self::completed(&saved);
        Self {
            #[cfg(test)]
            filled_bucket: false,
            saved,
            complete,
            visible: Bits::new(tree::count()),
            changed: Vec::new(),
            resend: false,
            tab: None,
            slots: [(ItemId(0), 0); 41],
            age: 0,
            nether_entry: None,
            lava_start: None,
            levitating: None,
        }
    }
    fn completed(saved: &Saved) -> Bits {
        let mut complete = Bits::new(tree::count());
        if !saved.is_empty() {
            for i in 0..tree::count() as u16 {
                if saved.done(i) {
                    complete.set(i, true);
                }
            }
        }
        complete
    }

    /// Moves over to the advancements a reload has put in use.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn renumber(&mut self) {
        let old = self.saved.tree();
        if old == tree::Tree::current() {
            return;
        }
        self.tab = self.tab.and_then(|tab| tree::find(old.get(tab).id()));
        self.saved.renumber();
        self.complete = Self::completed(&self.saved);
        self.visible = Bits::new(tree::count());
        self.changed.clear();
        self.resend = true;
    }

    pub fn done(&self, i: u16) -> bool {
        self.complete.has(i)
    }

    /// Whether a criterion has been met.
    pub fn met(&self, criterion: u16) -> bool {
        self.saved.has(criterion)
    }

    /// A completed branch exposes its ancestors and two further display
    /// levels, stopping at hidden nodes. Recipes have no display at all.
    fn visibility(&self) -> Bits {
        let mut visible = self.complete.clone();
        for i in self.complete.ones() {
            let mut parent = tree::get(i).parent();
            while let Some(p) = parent {
                if visible.has(p) {
                    break;
                }
                visible.set(p, true);
                parent = tree::get(p).parent();
            }
            if tree::get(i).display().is_empty() {
                continue;
            }
            let shown =
                |&child: &u16| !tree::get(child).hidden() && !tree::get(child).display().is_empty();
            for child in tree::get(i).children().iter().copied().filter(shown) {
                visible.set(child, true);
                for grandchild in tree::get(child).children().iter().copied().filter(shown) {
                    visible.set(grandchild, true);
                }
            }
        }
        visible
    }
    fn packet(&mut self, reset: bool, show: bool) -> Option<bytes::Bytes> {
        if !reset && self.changed.is_empty() {
            return None;
        }
        let visible = self.visibility();
        let mut added = Vec::new();
        let mut removed = Vec::new();
        for i in 0..tree::count() as u16 {
            match (self.visible.has(i) && !reset, visible.has(i)) {
                (true, false) => removed.push(i),
                (false, true) => added.push(i),
                _ => {}
            }
        }
        self.changed.retain(|&i| visible.has(i));
        self.changed.extend_from_slice(&added);
        self.changed.sort_unstable();
        self.changed.dedup();
        let body = (reset || !self.changed.is_empty() || !removed.is_empty()).then(|| {
            encode(&UpdateAdvancements {
                reset,
                added: &added,
                removed: &removed,
                changed: &self.changed,
                show,
                date: &|c| self.saved.date(c).map(Date::millis),
            })
        });
        self.visible = visible;
        self.changed.clear();
        if self.changed.capacity() > 64 {
            self.changed = Vec::new();
        }
        body
    }
}

pub(super) fn display_name(i: u16) -> Text {
    let entry = tree::get(i);
    let Some(display) = Display::read(entry) else {
        return Text::plain(entry.id());
    };
    let colour = if display.frame == "challenge" {
        "dark_purple"
    } else {
        "green"
    };
    let tooltip = display
        .title
        .clone()
        .color(colour)
        .append(Text::plain("\n"))
        .append(display.description);
    Text::translate(
        "chat.square_brackets",
        [display.title.hover_text(tooltip).into()],
    )
    .color(colour)
}

impl Game {
    pub(super) fn select_tab(&mut self, index: usize, tab: &str) {
        let player = &mut self.players[index];
        let selected = tree::find(tab).filter(|&i| {
            let entry = tree::get(i);
            entry.parent().is_none() && !entry.display().is_empty()
        });
        if selected != player.progress.tab {
            player.progress.tab = selected;
            player.send(&SelectAdvancementsTab(selected));
        }
    }

    pub(super) fn flush_advancements(&mut self, index: usize, reset: bool, show: bool) {
        let player = &mut self.players[index];
        if let Some(packet) = player.progress.packet(reset, show) {
            player.send_bytes(packet);
        }
    }

    pub(super) fn change_advancement(
        &mut self,
        index: usize,
        i: u16,
        criterion: Option<u16>,
        grant: bool,
    ) -> bool {
        let progress = &mut self.players[index].progress;
        let before = progress.done(i);
        if grant && before && criterion.is_none() {
            return false;
        }
        let date = grant.then(Date::now);
        let criteria = criterion.map_or_else(|| tree::get(i).criteria(), |c| c..c + 1);
        let mut changed = false;
        for c in criteria {
            changed |= progress.saved.set(c, date);
        }
        if !changed {
            return false;
        }
        let done = progress.saved.done(i);
        progress.complete.set(i, done);
        progress.changed.push(i);
        if !before && done {
            self.reward(index, i);
        }
        true
    }

    /// Gives a player the rewards that were stopped. The next tick does, or
    /// before that `settle_now`.
    pub(super) fn settle_rewards(&mut self, index: usize) {
        for table in std::mem::take(&mut self.players[index].owed) {
            self.award_loot(index, table, true);
        }
    }

    /// Does it before a save or before they leave, which can't wait for the
    /// next tick. A file only says that the advancement is done, not that
    /// its reward is still to come.
    pub(super) fn settle_now(&mut self, index: usize) {
        if !self.players[index].owed.is_empty() {
            tables::apart(|| self.settle_rewards(index));
        }
    }

    /// Gives a player the loot of an advancement. If its table is stopped it
    /// gets a second go in the next tick, which has steps of its own.
    pub(super) fn award_loot(&mut self, index: usize, table: &'static str, again: bool) {
        let rolled = crate::loot::command_roll(
            &mut self.world,
            table,
            &glowberry_protocol::item::ItemStack::EMPTY,
            None,
            self.players[index].luck(),
            Stage::when(|| {
                let player = &self.players[index];
                let cast = Cast::around(&self.players, &self.entities);
                Stage::new(cast.by(Who::Player(player))).at(player.position)
            }),
        );
        let stacks = match rolled {
            Ok(stacks) => stacks,
            Err(stock) if again => stock.take(),
            Err(_) => return self.players[index].owed.push(table),
        };
        for stack in stacks {
            let remainder = self.players[index].inventory.add(stack);
            self.drop_given_item(index, remainder);
        }
    }

    fn reward(&mut self, index: usize, i: u16) {
        let entry = tree::get(i);
        for table in entry.loot() {
            self.award_loot(index, table, false);
        }
        let player = &mut self.players[index];
        if entry.experience() != 0 {
            player.experience.add(entry.experience());
            player.sync_experience();
        }
        for recipe in entry.recipes() {
            player.inventory.recipe_book_mut().award(recipe);
        }
        if !entry.display().is_empty()
            && self
                .world
                .game_rules()
                .get_bool("minecraft:show_advancement_messages", true)
            && let Some(display) = Display::read(entry)
            && display.announce
        {
            let key = match display.frame {
                "goal" => "chat.type.advancement.goal",
                "challenge" => "chat.type.advancement.challenge",
                _ => "chat.type.advancement.task",
            };
            let text = Text::translate(
                key,
                [
                    commands::display_name(self.world.board(), player).into(),
                    display_name(i).into(),
                ],
            );
            self.announce(&text);
        }
        if let Some(function) = entry.function() {
            commands::functions::reward(self, index, function);
        }
    }

    fn dispatch(
        &mut self,
        index: usize,
        listeners: impl IntoIterator<Item = &'static tree::Listener>,
        event: Event<'_>,
    ) {
        let progress = &self.players[index].progress;
        let mut matched = SmallVec::<[(u16, u16); 4]>::new();
        for listener in listeners {
            if !progress.done(listener.advancement)
                && !progress.saved.has(listener.criterion)
                && event.matches(self, index, listener.conditions().as_ref())
            {
                matched.push((listener.advancement, listener.criterion));
            }
        }
        for (i, c) in matched {
            self.change_advancement(index, i, Some(c), true);
        }
    }

    pub(super) fn trigger(&mut self, index: usize, trigger: &str, event: Event<'_>) {
        #[cfg(test)]
        {
            if trigger == "minecraft:filled_bucket" {
                self.players[index].progress.filled_bucket = true;
            }
            if let Some(trace) = &mut self.world.trace {
                let id = self.players[index].entity_id;
                trace.push(crate::world::Traced::Criterion(id, trigger.into()));
            }
        }
        self.dispatch(index, tree::listeners(trigger), event);
    }

    /// A newly learnt recipe may itself finish an advancement. Walk the
    /// pending entries to a fixed point before sending a single book update.
    pub(super) fn flush_book(&mut self, index: usize) {
        let mut at = 0;
        while let Some(&recipe) = self.players[index]
            .inventory
            .recipe_book()
            .pending()
            .get(at)
        {
            at += 1;
            let id = book_recipe_at(recipe).id();
            self.dispatch(index, tree::for_recipe(recipe), Event::default());
            self.trigger(
                index,
                "minecraft:recipe_unlocked",
                Event {
                    recipe: Some(id),
                    ..Default::default()
                },
            );
        }
        let Player { inventory, out, .. } = &mut self.players[index];
        inventory.recipe_book_mut().flush(&mut Player::sink(out));
    }

    pub(super) fn menu_criteria(&mut self, index: usize) {
        let inventory = &mut self.players[index].inventory;
        let brewed = std::mem::take(&mut inventory.took_potion);
        for (recipe, ingredients) in std::mem::take(&mut inventory.recipe_book_mut().crafted) {
            self.trigger(
                index,
                "minecraft:recipe_crafted",
                Event {
                    recipe: Some(recipe),
                    ingredients: &ingredients,
                    ..Default::default()
                },
            );
        }
        if brewed {
            self.trigger(index, "minecraft:brewed_potion", Event::default());
        }
    }

    pub(super) fn inventory_criteria(&mut self, index: usize) {
        let player = &mut self.players[index];
        let mut changed = SmallVec::<[ItemId; 4]>::new();
        for (old, stack) in player
            .progress
            .slots
            .iter_mut()
            .zip(player.inventory.watched_slots())
        {
            let item = if stack.is_empty() {
                ItemId(0)
            } else {
                stack.item()
            };
            let current = (item, stack.count().clamp(0, 255) as u8);
            if *old != current {
                *old = current;
                changed.push(item);
            }
        }
        if changed.is_empty() {
            return;
        }
        for item in changed {
            if item.0 != 0 {
                self.dispatch(index, tree::for_item(item), Event::default());
            }
        }
        self.trigger(index, "minecraft:inventory_changed", Event::default());
    }

    pub(super) fn tick_advancements(&mut self, index: usize, reset: bool) {
        let tick = *self
            .tick_listeners
            .get_or_insert_with(|| tree::listeners("minecraft:tick"));
        if !tick.is_empty() {
            self.dispatch(index, tick, Event::default());
        }
        self.inventory_criteria(index);
        self.tick_locations(index);
        self.flush_book(index);
        // Vanilla carries out several reloads in a row before it gets here.
        let more = self.reloads.as_ref().is_some_and(|r| r.holds_load());
        let resend = !more && std::mem::take(&mut self.players[index].progress.resend);
        self.flush_advancements(index, reset || resend, true);
    }
}

impl Game {
    pub(super) fn block_criteria(
        &mut self,
        index: usize,
        at: super::BlockPos,
        before: glowberry_data::BlockState,
        held: &super::ItemStack,
        result: crate::block::UseResult,
    ) {
        use crate::block::UseResult;
        if let UseResult::Placed(pos) = result {
            self.trigger(
                index,
                "minecraft:placed_block",
                Event {
                    at: Some(pos),
                    state: Some(self.world.block(pos)),
                    item: Some(held),
                    ..Default::default()
                },
            );
        }
        // Copper tools target the finish being removed. Interactions such
        // as charging an anchor check the block after the click instead.
        let state = if before.copper_finish().is_some() {
            before
        } else {
            self.world.block(at)
        };
        let event = || Event {
            at: Some(at),
            state: Some(state),
            item: Some(held),
            ..Default::default()
        };
        let trigger = if result == UseResult::DefaultAction {
            "minecraft:default_block_use"
        } else {
            "minecraft:item_used_on_block"
        };
        self.trigger(index, trigger, event());
        self.trigger(index, "minecraft:any_block_use", event());
    }

    pub(super) fn target_criteria(
        &mut self,
        slot: crate::entity::Slot,
        point: [f64; 3],
        power: u8,
    ) {
        let owner = if slot.pool() == crate::entity::ARROWS {
            self.entities.arrow(slot).owner
        } else {
            self.entities.fireball(slot).owner
        };
        if let Some(index) = self.players.iter().position(|p| p.uuid.as_u128() == owner) {
            self.players[index]
                .statistics
                .custom(glowberry_data::custom_stat::TARGET_HIT);
            self.trigger(
                index,
                "minecraft:target_hit",
                Event {
                    position: Some(point),
                    count: Some(power.into()),
                    direct: Some(self.entities.description(slot).0),
                    ..Default::default()
                },
            );
        }
    }

    pub(super) fn summon_criteria(&mut self, slot: crate::entity::Slot) {
        let bounds = self.entities.mob(slot).bbox();
        let area = glowberry_data::Aabb {
            min: bounds.min.map(|n| n - 5.),
            max: bounds.max.map(|n| n + 5.),
        };
        for index in 0..self.players.len() {
            if crate::entity::intersects(&area, &self.players[index].hitbox()) {
                self.trigger(
                    index,
                    "minecraft:summoned_entity",
                    Event {
                        mob: Some(slot),
                        ..Default::default()
                    },
                );
            }
        }
    }

    pub(super) fn arrow_criteria(
        &mut self,
        index: usize,
        slot: crate::entity::Slot,
        victim: glowberry_data::EntityTypeId,
    ) {
        let listeners = tree::listeners("minecraft:killed_by_arrow");
        if listeners.is_empty() {
            return;
        }
        let arrow = self.entities.arrow_mut(slot);
        let mut victims = SmallVec::<[&str; 5]>::new();
        if let Some(hits) = &mut arrow.pierced {
            let hits = std::sync::Arc::make_mut(hits);
            hits.last_mut().expect("current arrow hit").killed = Some(victim);
            victims.extend(hits.iter().filter_map(|hit| hit.killed.map(|id| id.name())));
        } else {
            victims.push(victim.name());
        }
        let weapon = arrow.weapon.clone();
        self.dispatch(
            index,
            listeners,
            Event {
                victims: &victims,
                item: Some(&weapon),
                ..Default::default()
            },
        );
    }

    pub(super) fn attack_criteria(
        &mut self,
        index: usize,
        victim: Victim,
        source: &str,
        direct: Option<i32>,
        amount: f32,
        killed: bool,
    ) {
        let direct = direct
            .and_then(|id| self.entities.by_id(id))
            .map(|slot| self.entities.description(slot).0)
            .unwrap_or("minecraft:player");
        let event = || Event {
            victim: Some(victim),
            entity: Some("minecraft:player"),
            damage: Some(source),
            direct: Some(direct),
            dealt: amount,
            ..Default::default()
        };
        self.trigger(index, "minecraft:player_hurt_entity", event());
        if killed {
            let kind = match victim {
                Victim::Player(_) => "minecraft:player",
                Victim::Entity(slot) => self.entities.mob(slot).type_id.name(),
            };
            self.players[index]
                .statistics
                .kill(glowberry_data::EntityTypeId::from_name(kind).unwrap());
            self.dispatch(index, tree::for_kill(kind), event());
            // The registered captain trigger is separate from the stock
            // advancement, which tests the banner on player_killed_entity.
            if let Victim::Entity(slot) = victim
                && !tree::listeners("minecraft:voluntary_exile").is_empty()
            {
                let victim = self.entities.mob(slot);
                if glowberry_data::tags::entity_type::RAIDERS.contains(victim.type_id.0)
                    && victim.extra.as_deref().is_some_and(|nbt| {
                        nbt.bool("PatrolLeader") == Some(true) && !nbt.contains("RaidId")
                    })
                {
                    self.trigger(index, "minecraft:voluntary_exile", event());
                }
            }
        }
    }
}
