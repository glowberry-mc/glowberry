//! Item use can finish without feeding the player, as with milk and potions.

use glowberry_data::{
    ItemId, SoundEventId, StaticRegistry, TagKey,
    food::{self, Action, Food},
};
use glowberry_protocol::{
    encode,
    item::{Component, ComponentValue as V, ItemStack},
    packets::{
        block::{self, Hand},
        play::{self, Sound, SoundSource},
    },
};

use super::{Game, effects::Living, play::GameMode};
use crate::{
    effects::{Effect, EffectId},
    enchantments::component,
    entity::{Slot, mob::block_at},
};

pub(super) struct Meal {
    pub food: Option<Food>,
    pub ticks: u16,
}

pub(super) fn meal(stack: &ItemStack) -> Option<Meal> {
    let default = food::get(stack.item());
    let ticks = match component(stack, "minecraft:consumable") {
        Some(Some(Component::Other(V::Record(values)))) => match values.first() {
            Some(V::Float(seconds)) => (f32::from_bits(*seconds) * 20.0) as u16,
            _ => return None,
        },
        None => default?.ticks,
        _ => return None,
    };
    let food = match component(stack, "minecraft:food") {
        Some(Some(Component::Other(V::Record(values)))) => match values.as_ref() {
            [V::VarInt(nutrition), V::Float(saturation), V::Bool(always)] => Some(Food {
                nutrition: *nutrition,
                saturation: f32::from_bits(*saturation),
                always: *always,
            }),
            _ => return None,
        },
        None => default.and_then(|item| item.food),
        Some(None) => None,
        _ => return None,
    };
    Some(Meal { food, ticks })
}

/// The bowl or bottle a meal leaves behind.
pub(super) fn remainder(stack: &ItemStack) -> ItemStack {
    match component(stack, "minecraft:use_remainder") {
        Some(Some(Component::Other(V::Stack(stack)))) => stack.clone(),
        None => food::get(stack.item())
            .and_then(|food| food.remainder)
            .and_then(ItemId::from_name)
            .map_or(ItemStack::EMPTY, |item| ItemStack::new(item, 1, None)),
        _ => ItemStack::EMPTY,
    }
}

impl Game {
    pub(super) fn finish_eating(
        &mut self,
        index: usize,
        hand: Hand,
        slot: usize,
        stack: &ItemStack,
    ) {
        let Some(meal) = meal(stack) else { return };
        self.trigger(
            index,
            "minecraft:consume_item",
            super::advancements::Event {
                item: Some(stack),
                ..Default::default()
            },
        );
        let drink = self.food_sound(Living::Player(index), stack, false);
        let player = &mut self.players[index];
        player.statistics.used(stack.item());
        if let Some(food) = meal.food {
            player.vitals.eat(food.nutrition, food.saturation);
        }
        if player.game_mode != GameMode::Creative {
            let remainder = remainder(stack);
            player.inventory.consume(hand == Hand::Off, 1);
            if !remainder.is_empty() {
                if player.inventory.slot(slot).is_empty() {
                    player.inventory.set_slot(slot, remainder);
                } else {
                    player.inventory.add_or_throw(remainder);
                }
            }
        }
        if meal.food.is_some() {
            self.food_sound(Living::Player(index), stack, true);
            let pitch = 0.9 + self.rng.next_f32() * 0.1;
            self.observer_sound(index, "minecraft:entity.player.burp", 0.5, pitch);
        }
        self.take_effect(Living::Player(index), stack);
        // Chorus fruit has moved them by now.
        let position = self.players[index].position;
        let event = if drink {
            glowberry_data::game_event::DRINK
        } else {
            glowberry_data::game_event::EAT
        };
        self.world
            .game_event(&self.rules, event, position, false, None);
        let (group, ticks) = super::cooldowns::settings(stack);
        self.players[index].start_cooldown(group, ticks);
        self.throw_from_inventory(index);
    }

    /// What a finished meal does to whoever ate it, short of feeding them.
    pub(super) fn take_effect(&mut self, target: Living, stack: &ItemStack) {
        let default = food::get(stack.item());
        let omen = match component(stack, "minecraft:ominous_bottle_amplifier") {
            Some(Some(Component::Other(V::VarInt(level)))) => u8::try_from(*level).ok(),
            None => default.and_then(|item| item.omen),
            _ => None,
        };
        if let Some(level) = omen {
            self.add_effect(target, Effect::bad_omen(level));
        }
        if let Some(Some(Component::Other(V::List(effects)))) =
            component(stack, "minecraft:suspicious_stew_effects")
        {
            for effect in effects {
                if let V::Record(values) = effect
                    && let [V::VarInt(id), V::VarInt(duration)] = values.as_ref()
                    && let Ok(id) = (*id).try_into()
                {
                    self.add_effect(target, Effect::new(EffectId(id), *duration, 0, true));
                }
            }
        }
        for effect in crate::potion::scaled(stack) {
            self.apply_potion(target, effect, 1.0, Default::default());
        }
        match component(stack, "minecraft:consumable") {
            Some(Some(Component::Other(V::Record(values)))) => {
                if let Some(V::List(effects)) = values.get(4) {
                    self.consume_actions(target, effects);
                }
            }
            None => {
                if let Some(item) = default {
                    self.default_actions(target, item.effects);
                }
            }
            _ => {}
        }
    }

    /// A mob gets through one of what it holds. Returns what is left of it.
    pub(super) fn mob_eats(&mut self, slot: Slot, stack: &ItemStack) -> ItemStack {
        let eater = Living::Mob(slot);
        for finish in [false, true] {
            self.food_sound(eater, stack, finish);
        }
        self.take_effect(eater, stack);
        let pos = self.entities.mob(slot).pos;
        self.mob_event(slot, glowberry_data::game_event::EAT, pos);
        let rest = stack.with_count(stack.count() - 1);
        if rest.is_empty() {
            remainder(stack)
        } else {
            rest
        }
    }

    pub(super) fn consume_actions(&mut self, target: Living, effects: &[V]) {
        let registry =
            StaticRegistry::get("minecraft:consume_effect_type").expect("consume effects");
        for effect in effects {
            let V::Record(fields) = effect else { continue };
            let [V::VarInt(id), data] = fields.as_ref() else {
                continue;
            };
            match (registry.entries.get(*id as usize).copied(), data) {
                (Some("minecraft:apply_effects"), V::Record(group)) => {
                    if let [V::List(effects), V::Float(probability)] = group.as_ref()
                        && self.rng.next_f32() < f32::from_bits(*probability)
                    {
                        for effect in effects.iter().filter_map(Effect::from_component) {
                            self.add_effect(target, effect);
                        }
                    }
                }
                (Some("minecraft:clear_all_effects"), _) => {
                    self.clear_effects(target, None);
                }
                (Some("minecraft:remove_effects"), V::RegistryList(ids)) => {
                    for id in ids {
                        if let V::VarInt(id) = id
                            && let Ok(id) = u8::try_from(*id)
                        {
                            self.clear_effects(target, Some(EffectId(id)));
                        }
                    }
                }
                (Some("minecraft:remove_effects"), V::RegistryTag(name)) => {
                    self.remove_effect_tag(target, name);
                }
                (Some("minecraft:play_sound"), sound) => {
                    let at = target.position(self).map(|v| v.floor() + 0.5);
                    self.play_consume_sound(target, at, sound, None, 1., 1.);
                }
                (Some("minecraft:teleport_randomly"), V::Record(params)) => {
                    if let [V::Float(diameter), V::Bool(trail)] = params.as_ref() {
                        self.consume_teleport(target, f32::from_bits(*diameter), *trail);
                    }
                }
                _ => {}
            }
        }
    }

    fn remove_effect_tag(&mut self, target: Living, name: &str) {
        if let Some(tag) = TagKey::lookup("minecraft:mob_effect", name) {
            for &id in tag.ids() {
                self.clear_effects(target, Some(EffectId(id as u8)));
            }
        }
    }

    fn default_actions(&mut self, target: Living, actions: &[Action]) {
        for action in actions {
            match *action {
                Action::Apply(chance, effects) => {
                    if self.rng.next_f32() < chance {
                        for &(name, duration, amplifier) in effects {
                            let id = EffectId::named(name).expect("default food effect");
                            self.add_effect(target, Effect::new(id, duration, amplifier, true));
                        }
                    }
                }
                Action::Clear => {
                    self.clear_effects(target, None);
                }
                Action::Remove(name) => {
                    if let Some(tag) = name.strip_prefix('#') {
                        self.remove_effect_tag(target, tag);
                    } else if let Some(id) = EffectId::named(name) {
                        self.clear_effects(target, Some(id));
                    }
                }
                Action::Sound(sound) => self.entity_sound_from(
                    sound,
                    target.position(self).map(|v| v.floor() + 0.5),
                    1.,
                    1.,
                    target.sound_source(self),
                ),
                Action::Teleport(diameter, trail) => self.consume_teleport(target, diameter, trail),
            }
        }
    }

    fn consume_teleport(&mut self, target: Living, diameter: f32, trail: bool) {
        if !diameter.is_finite() || diameter <= 0. {
            return;
        }
        let Some(to) = self.random_landing(target, diameter, crate::rng::Rng::next_f64) else {
            return;
        };
        let origin = target.position(self);
        self.world.game_event(
            &self.rules,
            glowberry_data::game_event::TELEPORT,
            origin,
            false,
            None,
        );
        let (sound, source) = match target {
            Living::Player(index) => {
                let player = &mut self.players[index];
                player.vitals.fall_distance = 0.;
                let rotation = [player.yaw, player.pitch];
                self.teleport_player(index, to, rotation, [false; 5]);
                (
                    "minecraft:item.chorus_fruit.teleport",
                    SoundSource::Players as i32,
                )
            }
            Living::Mob(slot) => {
                let mob = self.entities.mob_mut(slot);
                mob.pos = to;
                mob.fall = 0.;
                mob.reset_navigation();
                mob.sync.mark_urgent();
                self.entities.refile(slot, origin);
                if self.entities.links.may_have_riders(slot) {
                    self.seat_riders(self.entities.mob(slot).id, None);
                }
                let mob = self.entities.mob(slot);
                let puff = play::EntityEvent {
                    entity_id: mob.id,
                    event: 46,
                };
                let source = mob.sound_source();
                let own = mob.type_id.name().replace(':', ":entity.") + ".teleport";
                self.broadcast_entity(puff.entity_id, encode(&puff));
                let own = SoundEventId::from_name(&own).map(SoundEventId::name);
                (
                    own.unwrap_or("minecraft:item.chorus_fruit.teleport"),
                    source,
                )
            }
            Living::Stand(_) => return,
        };
        if trail {
            self.teleport_trail(block_at(origin), block_at(to));
        }
        self.entity_sound_from(sound, to, 1., 1., source);
    }

    fn random_landing(
        &mut self,
        target: Living,
        diameter: f32,
        mut draw: impl FnMut(&mut crate::rng::Rng) -> f64,
    ) -> Option<[f64; 3]> {
        let bounds = target.bounds(self);
        let width = bounds.max[0] - bounds.min[0];
        let height = bounds.max[1] - bounds.min[1];
        let bottom = self.world.min_y();
        let top = bottom + self.dimension().logical_height() - 1;
        // Vanilla accepts zero logical height but throws when clamping the landing.
        if top < bottom {
            return None;
        }
        for attempt in 0..16 {
            let origin = target.position(self);
            let mut point = origin.map(|v| v + (draw(&mut self.rng) - 0.5) * f64::from(diameter));
            // Only the first candidate is relative to the seat.
            if attempt == 0 {
                match target {
                    Living::Player(index) => self.dismount(index),
                    other => self.unseat(other.id(self)),
                }
            }
            point[1] = point[1].clamp(bottom as f64, top as f64);
            let border = self.world.border();
            for (axis, [lo, hi]) in [0, 2].into_iter().zip(border.bounds()) {
                point[axis] = point[axis].clamp(lo, hi);
            }
            // A clamped centre still fails if the hitbox crosses the border.
            if border.distance(point[0], point[2]) < width * 0.5 {
                continue;
            }
            // minecraft:consumable_does_not_teleport_to is empty in stock data.
            if let Some(to) = self.teleport_landing(point, width, height, None) {
                return Some(to);
            }
        }
        None
    }

    fn observer_sound(&mut self, index: usize, name: &str, volume: f32, pitch: f32) {
        let position = self.players[index].position;
        let Some(sound) = SoundEventId::from_name(name) else {
            return;
        };
        self.broadcast_entity_sound(position, 16., Some(index), |seed| {
            encode(&block::Sound {
                sound,
                source: SoundSource::Players as i32,
                position,
                volume,
                pitch,
                seed,
            })
        });
    }

    /// Returns whether the consumable uses the drinking animation.
    pub(super) fn food_sound(&mut self, eater: Living, stack: &ItemStack, finish: bool) -> bool {
        let default = food::get(stack.item());
        let custom = match component(stack, "minecraft:consumable") {
            Some(Some(Component::Other(V::Record(values)))) => Some(values),
            _ => None,
        };
        let drink = custom.map_or_else(
            || default.is_some_and(|item| item.drink),
            |values| matches!(values.get(1), Some(V::VarInt(2))),
        );
        let (volume, pitch) = if finish {
            (1., 1. + (self.rng.next_f32() - self.rng.next_f32()) * 0.4)
        } else if drink {
            (0.5, 0.9 + self.rng.next_f32() * 0.1)
        } else {
            (
                0.5 + self.rng.below(2) as f32 * 0.5,
                1. + (self.rng.next_f32() - self.rng.next_f32()) * 0.2,
            )
        };
        // A player hears their own from their client.
        let except = match eater {
            Living::Player(index) => Some(index),
            Living::Mob(slot) if self.entities.mob(slot).flags.silent() => return drink,
            _ => None,
        };
        let at = eater.position(self);
        if let Some(values) = custom {
            if let Some(V::Optional(Some(sound))) = values.get(2) {
                self.play_consume_sound(eater, at, sound, except, volume, pitch);
            }
        } else if let Some(name) = default.and_then(|item| item.sound) {
            self.eating_sound(eater, at, name, except, volume, pitch);
        }
        drink
    }

    fn eating_sound(
        &mut self,
        eater: Living,
        position: [f64; 3],
        name: &str,
        except: Option<usize>,
        volume: f32,
        pitch: f32,
    ) {
        if let Some(index) = except {
            self.observer_sound(index, name, volume, pitch);
        } else {
            let source = eater.sound_source(self);
            self.entity_sound_from(name, position, volume, pitch, source);
        }
    }

    fn play_consume_sound(
        &mut self,
        eater: Living,
        position: [f64; 3],
        sound: &V,
        except: Option<usize>,
        volume: f32,
        pitch: f32,
    ) {
        match sound {
            V::VarInt(id) => {
                let sounds = StaticRegistry::get("minecraft:sound_event").expect("sound events");
                if let Some(&name) = sounds.entries.get((*id - 1) as usize) {
                    self.eating_sound(eater, position, name, except, volume, pitch);
                }
            }
            V::Record(inline_sound) => {
                let [V::VarInt(0), V::Record(event)] = inline_sound.as_ref() else {
                    return;
                };
                let [V::String(id), V::Optional(range)] = event.as_ref() else {
                    return;
                };
                let source = match eater.sound_source(self) {
                    5 => SoundSource::Hostile,
                    6 => SoundSource::Neutral,
                    _ => SoundSource::Players,
                };
                let fixed_range = match range.as_deref() {
                    Some(V::Float(range)) => Some(f32::from_bits(*range)),
                    _ => None,
                };
                self.broadcast_entity_sound(
                    position,
                    f64::from(fixed_range.unwrap_or(16.0)),
                    except,
                    |seed| {
                        encode(&Sound {
                            id,
                            fixed_range,
                            source: source as i32,
                            position,
                            volume,
                            pitch,
                            seed,
                        })
                    },
                );
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
