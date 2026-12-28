//! Both hands use the same component lookup. Resolve it only on a lethal hit.

use std::borrow::Cow;

use glowberry_data::{DamageKind, tags};
use glowberry_protocol::{
    encode,
    item::{Component, ComponentType, ComponentValue as V, ItemStack},
    packets::play,
};

use super::{Game, effects::Living};

fn protection(stack: &ItemStack) -> Option<Cow<'_, [V]>> {
    const KEY: &str = "minecraft:death_protection";
    if stack.is_empty() {
        return None;
    }
    let kind = ComponentType::from_name(KEY)?;
    match stack.patch().and_then(|patch| patch.get(kind)) {
        Some(Some(Component::Other(V::List(actions)))) => Some(Cow::Borrowed(actions)),
        Some(_) => None,
        None => {
            let default = super::commands::json_to_nbt(&stack.item().default_component(KEY)?);
            let Component::Other(V::List(actions)) = kind.decode_nbt(&default)? else {
                return None;
            };
            Some(Cow::Owned(actions.into_vec()))
        }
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
            let Some(actions) = protection(&stack) else {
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
                    if remaining.is_empty() {
                        mob.strip([u8::from(off)]);
                    } else {
                        mob.set_equipment(hand, &remaining, None);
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
            self.consume_actions(target, &actions);
            let body = encode(&play::EntityEvent {
                entity_id,
                event: 35,
            });
            match target {
                Living::Player(_) => self.broadcast_player(entity_id, body),
                Living::Mob(_) | Living::Stand(_) => self.broadcast_entity(entity_id, body),
            }
            return true;
        }
        false
    }
}
