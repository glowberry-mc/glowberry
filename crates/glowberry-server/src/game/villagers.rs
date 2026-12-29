//! Trading with villagers: opening the menu, settling each trade with the
//! villager and ending trade when the villager can no longer be reached.

use crate::entity::mob::{vanilla::mounts::WANDERER, villager::Villager};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{Text, encode, packets::play};

use super::{
    Game, Player,
    effects::Living,
    mobs::{custom_name, distance_to_box},
};
use crate::{
    container::{OpenContainer, Progress},
    effects::{Effect, EffectId},
    entity::{
        Entities, Slot,
        mob::villager::{Draws, GossipKind, MAX_DRAWS, UNHAPPY_TICKS},
    },
};

mod brain;
mod breeding;
mod farming;
#[cfg(test)]
mod tests;

fn trade_limit(player: &Player) {
    player.send(&play::SystemChat {
        text: &Text::plain("These trades exceeded the server's limits."),
        overlay: false,
    });
}

// A pending level can also mean the queue is full or a map is still on its way.
fn check_level_draw(villager: &Villager, trader: i32, draws: &Draws, player: &Player) {
    if villager.pending_level
        && glowberry_data::villagers::trade_sets(villager.profession_name()).is_some()
        && draws.len() < MAX_DRAWS
        && !draws.iter().any(|d| d.trader == trader)
    {
        trade_limit(player);
    }
}

/// How far past their own reach a player can trade, as vanilla allows.
const TRADE_REACH: f64 = 3.0 + 4.0;

/// Ticks after a trade or an answer before the villager answers again.
const ANSWER_GAP: u64 = 20;

impl Game {
    /// A player used a villager with `hand`. Returns false when the villager
    /// leaves the interaction to whatever the held item does.
    pub(super) fn use_villager(&mut self, index: usize, slot: Slot, main_hand: bool) -> bool {
        let player = &self.players[index];
        let mob = self.entities.mob(slot);
        let wandering = mob.type_id.name() == WANDERER;
        if !wandering && mob.villager().is_none() {
            return false;
        }
        // A matching egg leaves trading closed even while the egg is on cooldown.
        let held = if main_hand {
            player.inventory.main_hand()
        } else {
            player.inventory.off_hand()
        };
        if self.rules.item_action(held.item()) == Some(crate::block::ItemAction::SpawnEgg)
            && super::mobs::utility::egg_data(held).is_some_and(|(kind, _)| kind == mob.type_id)
        {
            return false;
        }
        if mob.data::<Villager>().is_some_and(|v| v.customer.is_some()) {
            return false;
        }
        if mob.age < 0 {
            self.refuse_trade(slot);
            return true;
        }
        let (uuid, entity_id) = (player.uuid.as_u128(), player.entity_id);
        let hero = match player.effects.level("minecraft:hero_of_the_village") {
            0 => None,
            level => Some((level - 1) as u8),
        };
        let mob = self.entities.mob_mut(slot);
        let origin = crate::entity::mob::block_at(mob.pos);
        let trader = mob.id;
        let subject = mob.trade_subject(false);
        let needs_offers = mob.data::<Villager>().is_none_or(|v| v.offers.is_none());
        if needs_offers && !self.trade_draws.iter().any(|d| d.trader == trader) {
            if self.trade_draws.len() >= MAX_DRAWS
                && (wandering
                    || mob.villager().is_some_and(|v| {
                        glowberry_data::villagers::trade_sets(v.profession_name()).is_some()
                    }))
            {
                self.players[index].send(&play::SystemChat {
                    text: &Text::plain("Too many trades are waiting. Try again shortly."),
                    overlay: false,
                });
                return true;
            }
            if wandering {
                let mut v = Villager::new();
                v.wandering_offers(&mut self.world, &mut self.trade_draws, origin, mob);
                mob.data = Some(Box::new(v));
            } else {
                let villager = mob.villager_mut().unwrap();
                villager.add_level_offers(
                    &mut self.world,
                    &mut self.trade_draws,
                    trader,
                    origin,
                    villager.level,
                    subject.as_deref(),
                );
            }
        }
        let villager = mob.data_mut::<Villager>().expect("villager data");
        if villager.offers.is_none() {
            if let Some(draw) = self
                .trade_draws
                .iter_mut()
                .find(|draw| draw.trader == trader)
            {
                draw.customer.get_or_insert(entity_id);
            } else {
                // No offers and no suspended draw means the roll stopped here.
                trade_limit(&self.players[index]);
            }
            return true;
        } else if villager.pending_level && villager.can_level_up() {
            // A save or unload may have interrupted the previous level-up.
            villager.add_level_offers(
                &mut self.world,
                &mut self.trade_draws,
                trader,
                origin,
                villager.level + 1,
                subject.as_deref(),
            );
            check_level_draw(villager, trader, &self.trade_draws, &self.players[index]);
        }
        if villager.offers.as_ref().is_none_or(Vec::is_empty) {
            if main_hand {
                self.refuse_trade(slot);
            }
            return true;
        }
        self.players[index]
            .statistics
            .custom(glowberry_data::custom_stat::TALKED_TO_VILLAGER);
        if !wandering {
            villager.price_for(uuid, hero);
        }
        villager.customer = Some(entity_id);
        let progress = Progress {
            level: villager.level,
            xp: villager.xp,
            show: !wandering,
        };
        let offers = villager.offers.clone().unwrap_or_default();
        let profession = villager.profession_name();
        let title = custom_name(mob).unwrap_or_else(|| {
            let path = profession.strip_prefix("minecraft:").unwrap_or(profession);
            let key = if wandering {
                mob.ty.translation.to_string()
            } else {
                format!("{}.{path}", mob.ty.translation)
            };
            Text::from_nbt(Tag::compound(Compound::new().with("translate", key)))
        });
        self.close_open_container(index, false);
        let player = &mut self.players[index];
        player.next_container_id = player.next_container_id % 100 + 1;
        player.open_container = Some(OpenContainer::open_merchant(
            player.next_container_id,
            trader,
            &title,
            offers,
            progress,
            &player.inventory,
            &mut Player::sink(&player.out),
        ));
        true
    }

    /// A draw can outlive its menu, villager or job. Only update the original
    /// customer, and recheck reach before opening a delayed first menu.
    pub(super) fn finish_map_trades(&mut self) {
        let mut index = 0;
        while let Some(draw) = self.trade_draws.get(index) {
            if draw.dimension != self.dimension() {
                index += 1;
                continue;
            }
            let Some(slot) = self
                .entities
                .by_id(draw.trader)
                .filter(|&slot| Entities::is_mob(slot))
                .filter(|&slot| {
                    let mob = self.entities.mob(slot);
                    mob.health > 0.0 && mob.data::<Villager>().is_some_and(|v| draw.still_valid(v))
                })
            else {
                self.trade_draws.remove(index);
                continue;
            };
            if !self.trade_draws[index].advance(&mut self.world, Some(self.entities.mob(slot))) {
                index += 1;
                continue;
            }
            self.finish_draw(index, slot);
        }
    }

    fn finish_draw(&mut self, index: usize, slot: Slot) {
        let draw = self.trade_draws.remove(index).unwrap();
        let waiting = draw.customer;
        let stopped = draw.stopped();
        let mob = self.entities.mob_mut(slot);
        let villager = mob.data_mut::<Villager>().unwrap();
        draw.finish(villager);
        if stopped {
            if let Some(id) = waiting.or(villager.customer)
                && let Some(player) = self.players.iter().find(|p| p.entity_id == id)
            {
                trade_limit(player);
            }
            // Opening the menu here would start the same draw over, again
            // and again. The next click tries it once.
            return;
        }
        let customer = villager.customer;
        mob.sync.dirty = true;
        if let Some(id) = customer {
            if let Some(index) = self.players.iter().position(|p| p.entity_id == id) {
                self.reprice_for(index, slot);
            }
        } else if let Some(id) = waiting
            && let Some(index) = self.players.iter().position(|p| {
                p.entity_id == id
                    && p.open_container.is_none()
                    && distance_to_box(p.actor().eye_position(), mob.bbox())
                        < TRADE_REACH * TRADE_REACH
            })
        {
            self.use_villager(index, slot, true);
        }
    }

    /// The villager shakes its head and says no.
    fn refuse_trade(&mut self, slot: Slot) {
        let mob = self.entities.mob_mut(slot);
        mob.data_mut::<Villager>().expect("villager data").unhappy = UNHAPPY_TICKS;
        mob.sync.dirty = true;
        self.villager_says(slot, "minecraft:entity.villager.no");
    }

    fn villager_says(&mut self, slot: Slot, sound: &str) {
        let mob = self.entities.mob(slot);
        if mob.flags.silent() {
            return;
        }
        let pos = mob.pos;
        let pitch =
            (self.rng.next_f32() - self.rng.next_f32()) * 0.2 + if mob.age < 0 { 1.5 } else { 1.0 };
        self.entity_sound_from(sound, pos, 1.0, pitch, 6);
    }

    /// Picks a trade in the player's merchant menu, moving its costs into
    /// the payment slots.
    pub(super) fn select_trade(&mut self, index: usize, trade: i32) {
        if !self.trader_in_reach(index) {
            return;
        }
        let Player {
            inventory,
            open_container,
            out,
            ..
        } = &mut self.players[index];
        let Some(container) = open_container.as_mut() else {
            return;
        };
        container.select_trade(trade, inventory);
        container.send_changes(inventory, &self.world, &mut Player::sink(out));
        self.finish_trades(index);
    }

    /// Whether the villager in the player's merchant menu still trades with
    /// them, is alive and is within reach. True for any other menu.
    pub(super) fn trader_in_reach(&self, index: usize) -> bool {
        let player = &self.players[index];
        let Some(merchant) = player.open_container.as_ref().and_then(|c| c.merchant()) else {
            return true;
        };
        let Some(slot) = self
            .entities
            .by_id(merchant.trader)
            .filter(|&slot| Entities::is_mob(slot))
        else {
            return false;
        };
        let mob = self.entities.mob(slot);
        mob.health > 0.0
            && mob
                .data::<Villager>()
                .is_some_and(|villager| villager.customer == Some(player.entity_id))
            && distance_to_box(player.actor().eye_position(), mob.bbox())
                < TRADE_REACH * TRADE_REACH
    }

    /// The villager no longer trades with anyone.
    pub(super) fn stop_trading(&mut self, trader: i32) {
        if let Some(slot) = self
            .entities
            .by_id(trader)
            .filter(|&slot| Entities::is_mob(slot))
            && let Some(villager) = self.entities.mob_mut(slot).data_mut::<Villager>()
        {
            villager.customer = None;
        }
    }

    /// Settles the trades a click made with the villager, then answers.
    pub(super) fn finish_trades(&mut self, index: usize) {
        let Some(merchant) = self.players[index]
            .open_container
            .as_mut()
            .and_then(|c| c.merchant_mut())
        else {
            return;
        };
        let traded = std::mem::take(&mut merchant.traded);
        let answer = merchant.answer.take();
        let trader = merchant.trader;
        let Some(slot) = self.entities.by_id(trader).filter(|&slot| {
            Entities::is_mob(slot) && self.entities.mob(slot).data::<Villager>().is_some()
        }) else {
            return;
        };
        for offer in traded {
            self.settle_trade(index, slot, offer);
        }
        let mob = self.entities.mob_mut(slot);
        let villager = mob.data_mut::<Villager>().expect("villager data");
        if let Some(answer) = answer
            && self.ticks >= villager.answered + ANSWER_GAP
        {
            villager.answered = self.ticks;
            mob.hush();
            let sound = if answer {
                "minecraft:entity.villager.yes"
            } else {
                "minecraft:entity.villager.no"
            };
            self.villager_says(slot, sound);
        }
    }

    /// One trade with offer `offer`: the villager counts the use, gains its
    /// experience, may level up, and drops experience for the player.
    fn settle_trade(&mut self, index: usize, slot: Slot, offer: usize) {
        self.players[index]
            .statistics
            .custom(glowberry_data::custom_stat::TRADED_WITH_VILLAGER);
        self.trigger(
            index,
            "minecraft:villager_trade",
            super::advancements::Event {
                mob: Some(slot),
                ..Default::default()
            },
        );
        let uuid = self.players[index].uuid.as_u128();
        let mut orb = 3 + self.rng.below(4) as i32;
        let mob = self.entities.mob_mut(slot);
        mob.hush();
        let pos = mob.pos;
        let trader = mob.id;
        let wandering = mob.type_id.name() == WANDERER;
        let villager = mob.data_mut::<Villager>().expect("villager data");
        villager.answered = self.ticks;
        let Some(traded) = villager
            .offers
            .as_mut()
            .and_then(|offers| offers.get_mut(offer))
        else {
            return;
        };
        traded.uses += 1;
        let (xp, reward) = (traded.xp, traded.reward_exp);
        if !wandering {
            villager.xp = villager.xp.wrapping_add(xp);
            villager.traded_with = Some(uuid);
        }
        let levelled =
            villager.can_level_up() && !self.trade_draws.iter().any(|draw| draw.trader == trader);
        // A level still pending has had its reward already.
        let rewarded = levelled && !villager.pending_level;
        let level = villager.level;
        if levelled {
            let subject = mob.trade_subject(true);
            let villager = mob.data_mut::<Villager>().expect("villager data");
            villager.add_level_offers(
                &mut self.world,
                &mut self.trade_draws,
                trader,
                crate::entity::mob::block_at(pos),
                villager.level + 1,
                subject.as_deref(),
            );
            check_level_draw(villager, trader, &self.trade_draws, &self.players[index]);
        }
        let advanced = mob.data::<Villager>().is_some_and(|v| v.level > level);
        mob.sync.dirty = true;
        if rewarded {
            orb += 5;
            let regeneration = EffectId::named("minecraft:regeneration").expect("regeneration");
            self.add_effect(Living::Mob(slot), Effect::new(regeneration, 200, 0, true));
        }
        if rewarded || advanced {
            self.reprice_for(index, slot);
        }
        if reward {
            self.spawn_experience([pos[0], pos[1] + 0.5, pos[2]], orb);
        }
    }

    /// Refills and level ups send the current offers at the customer's prices.
    fn reprice_for(&mut self, index: usize, slot: Slot) {
        let player = &self.players[index];
        let uuid = player.uuid.as_u128();
        let hero = match player.effects.level("minecraft:hero_of_the_village") {
            0 => None,
            level => Some((level - 1) as u8),
        };
        let villager = self
            .entities
            .mob_mut(slot)
            .data_mut::<Villager>()
            .expect("villager data");
        self.players[index]
            .statistics
            .custom(glowberry_data::custom_stat::TALKED_TO_VILLAGER);
        villager.price_for(uuid, hero);
        let offers = villager.offers.clone().unwrap_or_default();
        let progress = Progress {
            level: villager.level,
            xp: villager.xp,
            show: true,
        };
        let player = &mut self.players[index];
        if let Some(container) = player.open_container.as_mut() {
            container.refresh_offers(offers);
            container.send_offers(progress, &mut Player::sink(&player.out));
        }
    }

    /// A villager's part of the tick that vanilla runs with its brain: it
    /// tells the village of a trade made last tick.
    pub(super) fn tick_villager(&mut self, slot: Slot) {
        let game_time = self.world.game_time();
        let mob = self.entities.mob_mut(slot);
        let id = mob.id;
        if mob.villager().is_none() {
            return;
        }
        if !mob.no_ai && mob.health > 0. {
            mob.remember_golem(mob.golem_memory().saturating_sub(1));
            // Spread the 200 tick scans across the village without a separate timer.
            if mob.ticks % 200 == mob.uuid.as_u128() as u32 % 200 {
                self.notice_golem(slot);
            }
        }
        let Some(villager) = self.entities.mob_mut(slot).villager_mut() else {
            return;
        };
        if !self.world.raids.has_hero && villager.brain.gift_approach != 0 {
            villager.brain.gift_approach = 0;
        }
        villager.age_gossip(game_time);
        if let Some(customer) = villager.traded_with.take() {
            villager.add_gossip(customer, GossipKind::Trading, 2);
            self.broadcast_entity(
                id,
                encode(&play::EntityEvent {
                    entity_id: id,
                    event: 14,
                }),
            );
        }
    }
}
