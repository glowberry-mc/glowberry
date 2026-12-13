//! Resolve a block before armour. The raised stack survives until the next
//! use tick, even if an inventory operation has already replaced that slot.
use super::*;
use crate::entity::ARROWS;
use glowberry_data::{SyncedRegistry, TagKey};
use glowberry_protocol::item::{Component, ComponentValue as Value};

const BLOCKS_ATTACKS: &str = "minecraft:blocks_attacks";

pub(in crate::game) fn can_block(stack: &ItemStack) -> bool {
    match enchantments::component(stack, BLOCKS_ATTACKS) {
        Some(patch) => patch.is_some(),
        None => stack.item().blocking().is_some(),
    }
}

struct Block {
    amount: f32,
    wear: u16,
    disable_scale: f32,
    sound: Option<&'static str>,
    disabled_sound: Option<&'static str>,
}

fn sound(value: &Value) -> Option<&'static str> {
    let Value::Optional(Some(sound)) = value else {
        return None;
    };
    let Value::VarInt(id) = **sound else {
        return None;
    };
    Some(SoundEventId(u16::try_from(id - 1).ok()?).name())
}

// Component patches replace the entire definition, including damage filters.
// Both paths resolve to a single amount before testing the wear threshold.
fn resolve(
    stack: &ItemStack,
    elapsed: u64,
    kind: DamageKind,
    damage: f32,
    facing: f64,
) -> Option<Block> {
    let name = kind.registry_name();
    let in_tag = |tag: &str| {
        TagKey::lookup("minecraft:damage_type", tag)
            .is_some_and(|tag| enchantments::damage_tag(name, tag))
    };
    let reduction = |angle: f32, base: f32, factor: f32| {
        if facing + 1.0e-7 >= f64::from(angle).to_radians().cos() {
            (base + damage * factor).clamp(0., damage)
        } else {
            0.
        }
    };
    let wear = |amount: f32, threshold: f32, base: f32, factor: f32| {
        if amount >= threshold {
            (base + amount * factor).floor() as u16
        } else {
            0
        }
    };
    let block = match enchantments::component(stack, BLOCKS_ATTACKS) {
        None => {
            let block = stack.item().blocking()?;
            let matches = |types: &[&str]| {
                types
                    .iter()
                    .any(|ty| ty.strip_prefix('#').map_or(*ty == name, in_tag))
            };
            if elapsed < u64::from(block.delay) || matches(block.bypass) {
                return None;
            }
            let amount = block
                .reductions
                .iter()
                .filter(|r| r.types.is_none_or(matches))
                .map(|r| reduction(r.angle, r.base, r.factor))
                .sum::<f32>()
                .min(damage);
            Block {
                amount,
                wear: wear(amount, block.threshold, block.base, block.factor),
                disable_scale: block.disable_scale,
                sound: block.sound,
                disabled_sound: block.disabled_sound,
            }
        }
        Some(Some(Component::Other(Value::Record(fields)))) => {
            use Value::{Float, List, Optional, Record, RegistryList, RegistryTag, VarInt};
            let [
                Float(delay),
                Float(scale),
                List(rules),
                Record(cost),
                Optional(bypass),
                block,
                disabled,
            ] = fields.as_ref()
            else {
                return None;
            };
            let [Float(threshold), Float(base), Float(factor)] = cost.as_ref() else {
                return None;
            };
            let id = SyncedRegistry::get("minecraft:damage_type")?.id_of(name)? as i32;
            let matches = |types: &Value| match types {
                RegistryTag(tag) => in_tag(tag),
                RegistryList(types) => types.iter().any(|ty| matches!(ty, VarInt(n) if *n == id)),
                _ => false,
            };
            if elapsed < (f32::from_bits(*delay) * 20.).round() as u64
                || bypass.as_deref().is_some_and(matches)
            {
                return None;
            }
            let mut amount = 0.;
            for rule in rules {
                if let Record(rule) = rule
                    && let [Float(angle), Optional(types), Float(base), Float(factor)] =
                        rule.as_ref()
                    && types.as_deref().is_none_or(matches)
                {
                    amount += reduction(
                        f32::from_bits(*angle),
                        f32::from_bits(*base),
                        f32::from_bits(*factor),
                    );
                }
            }
            if !amount.is_finite() {
                return None;
            }
            let amount = amount.min(damage);
            Block {
                amount,
                wear: wear(
                    amount,
                    f32::from_bits(*threshold),
                    f32::from_bits(*base),
                    f32::from_bits(*factor),
                ),
                disable_scale: f32::from_bits(*scale),
                sound: sound(block),
                disabled_sound: sound(disabled),
            }
        }
        _ => return None,
    };
    (block.amount > 0.).then_some(block)
}

impl Game {
    pub(in crate::game) fn blocked(
        &mut self,
        index: usize,
        kind: DamageKind,
        damage: f32,
        source: HitSource,
    ) -> f32 {
        let player = &self.players[index];
        let Some(draw) = &player.draw else {
            return 0.;
        };
        if source
            .direct
            .and_then(|id| self.entities.by_id(id))
            .is_some_and(|slot| slot.pool() == ARROWS && self.entities.arrow(slot).pierce > 0)
        {
            return 0.;
        }
        let pos = player.position;
        let direction = source
            .direction
            .or_else(|| source.cause.map(|(_, at)| [pos[0] - at[0], pos[2] - at[2]]));
        let Some([x, z]) = direction else {
            return 0.;
        };
        let [fx, fz] = player.forward();
        let facing = -(fx * x + fz * z) / x.hypot(z).max(f64::EPSILON);
        let Some(block) = resolve(
            &draw.stack,
            self.ticks.saturating_sub(draw.start),
            kind,
            damage,
            facing,
        ) else {
            return 0.;
        };
        let id = player.entity_id;
        let hand = draw.hand;
        let shield = draw.stack.item();
        let mut broken = false;
        if block.wear > 0 && draw.still_held(player) {
            self.damage_held_item(index, hand == Hand::Off, block.wear);
            let p = &mut self.players[index];
            let slot = super::super::bows::hand_slot(p, hand);
            let held = p.inventory.slot(slot);
            broken = held.is_empty();
            if let Some(draw) = &mut p.draw {
                draw.stack = held.clone();
            }
        }

        if !broken
            && matches!(
                kind,
                DamageKind::MobAttack
                    | DamageKind::PlayerAttack
                    | DamageKind::MaceSmash
                    | DamageKind::Spear
            )
            && let Some((attacker, _)) = source.cause
        {
            let disable = if let Some(p) = self.players.iter().find(|p| p.entity_id == attacker) {
                p.inventory.main_hand().item().melee().disable_ticks
            } else if let Some(slot) = self.entities.by_id(attacker).filter(|s| s.is_mob()) {
                self.entities
                    .mob(slot)
                    .equipment("mainhand")
                    .item()
                    .melee()
                    .disable_ticks
            } else {
                0
            };
            let disable = (f32::from(disable) * block.disable_scale).round() as u16;
            if let Some(disable) = NonZeroU16::new(disable) {
                let p = &mut self.players[index];
                p.combat.disabled = Some((shield, disable));
                p.send(&play::Cooldown {
                    item: shield,
                    ticks: i32::from(disable.get()),
                });
                self.cancel_bow(index);
                if let Some(sound) = block.disabled_sound {
                    self.entity_sound_from(sound, pos, 0.8, 0.9, 7);
                }
            }
        }

        // A full block still opens an immunity window with zero damage.
        let vitals = &mut self.players[index].vitals;
        if vitals.invulnerable_ticks <= 10 {
            if block.amount == damage {
                vitals.invulnerable_ticks = 20;
                vitals.last_hurt = 0.0;
            }
            if broken {
                self.broadcast_in(
                    self.dimension(),
                    &play::DamageEvent {
                        entity_id: id,
                        source_type: SyncedRegistry::get("minecraft:damage_type")
                            .unwrap()
                            .id_of(kind.registry_name())
                            .unwrap() as i32,
                        source_cause_id: source.cause.map(|(id, _)| id),
                        source_direct_id: source.direct,
                        source_position: None,
                    },
                );
            } else if let Some(sound) = block.sound {
                self.entity_sound_from(sound, pos, 1.0, 1.0, 7);
            }
            self.combat_sound_except(index, "minecraft:entity.player.hurt");
        }
        block.amount
    }
}
