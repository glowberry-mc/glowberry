//! Both hands use the same component lookup. Resolve it only on a lethal hit.

use glowberry_data::{DamageKind, tags};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{encode, item::ItemStack, packets::play};

use super::{Game, effects::Living};
use crate::{
    effects::{Effect, EffectId},
    enchantments,
};

fn protection(stack: &ItemStack) -> Option<Tag> {
    const KEY: &str = "minecraft:death_protection";
    if stack.is_empty() {
        return None;
    }
    match enchantments::component(stack, KEY) {
        Some(None) => None,
        Some(Some(_)) => stack
            .to_nbt(|_| {})?
            .compound_mut("components")?
            .remove(KEY),
        None => Some(super::commands::json_to_nbt(
            &stack.item().default_component(KEY)?,
        )),
    }
}

impl Game {
    pub(super) fn protect_death(&mut self, target: Living, kind: DamageKind) -> bool {
        if kind.has(tags::damage_type::BYPASSES_INVULNERABILITY) {
            return false;
        }
        for off in [false, true] {
            let hand = if off { "offhand" } else { "mainhand" };
            let stack = match target {
                Living::Player(i) => {
                    let inv = &self.players[i].inventory;
                    if off { inv.off_hand() } else { inv.main_hand() }.clone()
                }
                Living::Mob(slot) => self.entities.mob(slot).equipment(hand),
                // Nothing that finishes a stand can be survived.
                Living::Stand(_) => return false,
            };
            let Some(component) = protection(&stack) else {
                continue;
            };
            let entity_id = target.id(self);
            match target {
                Living::Player(i) => {
                    self.players[i].statistics.used(stack.item());
                    self.players[i].inventory.consume(off, 1);
                    self.players[i].vitals.health = 1.;
                    self.trigger(
                        i,
                        "minecraft:used_totem",
                        super::advancements::Event {
                            item: Some(&stack),
                            ..Default::default()
                        },
                    );
                }
                Living::Stand(_) => return false,
                Living::Mob(slot) => {
                    let mob = self.entities.mob_mut(slot);
                    mob.health = 1.;
                    let remaining = stack.with_count(stack.count() - 1);
                    let extra = std::sync::Arc::make_mut(mob.extra.as_mut().unwrap());
                    let equipment = extra.compound_mut("equipment").unwrap();
                    if let Some(nbt) = remaining.to_nbt(|_| {}) {
                        equipment.insert(hand, nbt);
                    } else {
                        equipment.remove(hand);
                        if equipment.is_empty() {
                            extra.remove("equipment");
                        }
                    }
                    self.broadcast_entity(
                        entity_id,
                        encode(&play::SetEquipment {
                            entity_id,
                            slots: &[(u8::from(off), remaining)],
                        }),
                    );
                }
            }
            if let Some(data) = component.as_compound() {
                self.death_effects(target, data);
            }
            let body = encode(&play::EntityEvent {
                entity_id,
                event: 35,
            });
            match target {
                Living::Player(_) => self.players.iter().for_each(|p| p.send_bytes(body.clone())),
                Living::Mob(_) | Living::Stand(_) => self.broadcast_entity(entity_id, body),
            }
            return true;
        }
        false
    }

    fn death_effects(&mut self, target: Living, data: &Compound) {
        for action in data
            .list("death_effects")
            .unwrap_or_default()
            .iter()
            .filter_map(Tag::as_compound)
        {
            match action.str("type") {
                Some("minecraft:clear_all_effects") => {
                    self.clear_effects(target, None);
                }
                Some("minecraft:apply_effects")
                    if self.rng.next_f32() < action.float("probability").unwrap_or(1.) =>
                {
                    for effect in action
                        .list("effects")
                        .unwrap_or_default()
                        .iter()
                        .filter_map(Tag::as_compound)
                    {
                        if let Some(id) = effect.str("id").and_then(EffectId::named) {
                            self.apply_potion(
                                target,
                                Effect::from_nbt(id, effect),
                                1.,
                                Default::default(),
                            );
                        }
                    }
                }
                _ => {}
            }
        }
    }
}
