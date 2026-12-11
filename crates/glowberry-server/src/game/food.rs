//! Food use, including effect and remainder components.

use glowberry_data::{ItemId, StaticRegistry, food};
use glowberry_protocol::{
    encode,
    item::{Component, ComponentType, ComponentValue as V, ItemStack},
    packets::{
        block::Hand,
        play::{Sound, SoundSource},
    },
};
use smallvec::SmallVec;

use super::{Game, effects::Living, play::GameMode};
use crate::effects::{Effect, EffectId};

pub(super) struct Meal {
    nutrition: i32,
    saturation: f32,
    pub always: bool,
    pub ticks: u16,
}

fn component<'a>(stack: &'a ItemStack, name: &str) -> Option<Option<&'a Component>> {
    stack.patch()?.get(ComponentType::from_name(name)?)
}

pub(super) fn meal(stack: &ItemStack) -> Option<Meal> {
    let default = food::get(stack.item());
    let (nutrition, saturation, always) = match component(stack, "minecraft:food") {
        Some(Some(Component::Other(V::Record(values)))) => match values.as_ref() {
            [V::VarInt(nutrition), V::Float(saturation), V::Bool(always)] => {
                (*nutrition, f32::from_bits(*saturation), *always)
            }
            _ => return None,
        },
        None => {
            let food = default?;
            (food.nutrition, food.saturation, food.always)
        }
        _ => return None,
    };
    let ticks = match component(stack, "minecraft:consumable") {
        Some(Some(Component::Other(V::Record(values)))) => match values.first() {
            Some(V::Float(seconds)) => (f32::from_bits(*seconds) * 20.0) as u16,
            _ => return None,
        },
        None => default?.ticks,
        _ => return None,
    };
    Some(Meal {
        nutrition,
        saturation,
        always,
        ticks,
    })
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
        let player = &mut self.players[index];
        player.vitals.eat(meal.nutrition, meal.saturation);
        let position = player.position;
        let default = food::get(stack.item());
        if player.game_mode != GameMode::Creative {
            let remainder = match component(stack, "minecraft:use_remainder") {
                Some(Some(Component::Other(V::Stack(stack)))) => stack.clone(),
                None => default
                    .and_then(|food| food.remainder)
                    .and_then(ItemId::from_name)
                    .map_or(ItemStack::EMPTY, |item| ItemStack::new(item, 1, None)),
                _ => ItemStack::EMPTY,
            };
            player.inventory.consume(hand == Hand::Off, 1);
            if !remainder.is_empty() {
                if player.inventory.slot(slot).is_empty() {
                    player.inventory.set_slot(slot, remainder);
                } else {
                    player.inventory.add_or_throw(remainder);
                }
            }
        }
        let target = Living::Player(index);
        let consumable = component(stack, "minecraft:consumable");
        match consumable {
            Some(Some(Component::Other(V::Record(values)))) => {
                if let Some(V::List(effects)) = values.get(4) {
                    let registry = StaticRegistry::get("minecraft:consume_effect_type")
                        .expect("consume effects");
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
                                    for effect in effects.iter().filter_map(Effect::from_component)
                                    {
                                        self.add_effect(target, effect);
                                    }
                                }
                            }
                            (Some("minecraft:clear_all_effects"), _) => {
                                self.clear_effects(target, None);
                            }
                            _ => {}
                        }
                    }
                }
            }
            None => {
                for &(chance, effects) in default.into_iter().flat_map(|food| food.effects) {
                    if self.rng.next_f32() < chance {
                        for &(name, duration, amplifier) in effects {
                            let id = EffectId::named(name).expect("default food effect");
                            self.add_effect(target, Effect::new(id, duration, amplifier, true));
                        }
                    }
                }
            }
            _ => {}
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
        match consumable {
            None => {
                if let Some(sound) = default.and_then(|food| food.sound) {
                    let pitch = 0.9 + self.rng.next_f32() * 0.2;
                    self.entity_sound_from(
                        sound,
                        position,
                        1.0,
                        pitch,
                        SoundSource::Players as i32,
                    );
                }
            }
            Some(Some(Component::Other(V::Record(values)))) => {
                if let Some(V::Optional(Some(sound))) = values.get(2) {
                    self.play_consume_sound(position, sound);
                }
            }
            _ => {}
        }
        self.throw_from_inventory(index);
    }

    fn play_consume_sound(&mut self, position: [f64; 3], sound: &V) {
        let pitch = 0.9 + self.rng.next_f32() * 0.2;
        match sound {
            V::VarInt(id) => {
                let sounds = StaticRegistry::get("minecraft:sound_event").expect("sound events");
                if let Some(&name) = sounds.entries.get((*id - 1) as usize) {
                    self.entity_sound_from(name, position, 1.0, pitch, SoundSource::Players as i32);
                }
            }
            V::Record(inline_sound) => {
                let [V::VarInt(0), V::Record(event)] = inline_sound.as_ref() else {
                    return;
                };
                let [V::String(id), V::Optional(range)] = event.as_ref() else {
                    return;
                };
                let fixed_range = match range.as_deref() {
                    Some(V::Float(range)) => Some(f32::from_bits(*range)),
                    _ => None,
                };
                self.broadcast_entity_sound(
                    position,
                    f64::from(fixed_range.unwrap_or(16.0)),
                    |seed| {
                        encode(&Sound {
                            id,
                            fixed_range,
                            source: SoundSource::Players,
                            position,
                            volume: 1.0,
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

pub(super) fn arrow_effects(stack: &ItemStack) -> SmallVec<[Effect; 2]> {
    let mut output = SmallVec::new();
    let Some(Some(Component::Other(V::Record(values)))) =
        component(stack, "minecraft:potion_contents")
    else {
        return output;
    };
    let [V::Optional(potion), _, V::List(custom), _] = values.as_ref() else {
        return output;
    };
    if let Some(V::VarInt(id)) = potion.as_deref()
        && let Some(registry) = StaticRegistry::get("minecraft:potion")
    {
        let slowness = match registry.entries.get(*id as usize).copied() {
            Some("minecraft:slowness") => Some((225, 0)),
            Some("minecraft:long_slowness") => Some((600, 0)),
            Some("minecraft:strong_slowness") => Some((50, 3)),
            _ => None,
        };
        if let Some((duration, amplifier)) = slowness {
            let effect = EffectId::named("minecraft:slowness").expect("slowness effect");
            output.push(Effect::new(effect, duration, amplifier, true));
        }
    }
    output.extend(custom.iter().filter_map(Effect::from_component));
    output
}
