//! A patch replaces all equippable fields, including any omitted defaults.
use super::*;
use crate::{enchantments, game::survival::tool_damage};
use ComponentValue as Value;
use glowberry_data::{EntityTypeId, SoundEventId, TagKey};

pub(crate) struct Wearable {
    pub swappable: bool,
    pub equip_on_interact: bool,
    pub damage_on_hurt: bool,
    pub shear: Option<SoundEventId>,
    pub sound: Option<SoundEventId>,
}

pub(crate) fn wearable(stack: &ItemStack, wearer: EntityTypeId) -> Option<Wearable> {
    wearable_by(stack, Some(wearer))
}

/// What it sounds like going on, whoever puts it on.
pub(crate) fn sound(stack: &ItemStack) -> Option<SoundEventId> {
    wearable_by(stack, None)?.sound
}

fn wearable_by(stack: &ItemStack, wearer: Option<EntityTypeId>) -> Option<Wearable> {
    equipment_slot(stack)?;
    let is = |test: &dyn Fn(EntityTypeId) -> bool| wearer.is_none_or(test);
    let tagged = |tag: &str| {
        is(&|wearer| {
            TagKey::lookup("minecraft:entity_type", tag).is_some_and(|t| t.contains(wearer.0))
        })
    };
    match crate::enchantments::component(stack, "minecraft:equippable") {
        None => {
            let data = stack.item().default_component("minecraft:equippable")?;
            let allows = |name: &str| {
                name.strip_prefix('#')
                    .map_or_else(|| is(&|wearer| name == wearer.name()), tagged)
            };
            if let Some(allowed) = data.get("allowed_entities")
                && !allowed.as_str().is_some_and(allows)
                && !allowed
                    .as_array()
                    .is_some_and(|list| list.iter().any(|entry| entry.as_str().is_some_and(allows)))
            {
                return None;
            }
            Some(Wearable {
                equip_on_interact: data["equip_on_interact"].as_bool().unwrap_or(false),
                swappable: data["swappable"].as_bool().unwrap_or(true),
                damage_on_hurt: data["damage_on_hurt"].as_bool().unwrap_or(true),
                shear: data["can_be_sheared"]
                    .as_bool()
                    .unwrap_or(false)
                    .then(|| {
                        SoundEventId::from_name(
                            data["shearing_sound"]
                                .as_str()
                                .unwrap_or("minecraft:item.shears.snip"),
                        )
                    })
                    .flatten(),
                sound: data["equip_sound"]
                    .as_str()
                    .and_then(SoundEventId::from_name),
            })
        }
        Some(Some(Component::Other(Value::Record(fields)))) => {
            let [
                _,
                Value::Optional(sound),
                _,
                _,
                Value::Optional(allowed),
                _,
                Value::Bool(swappable),
                Value::Bool(damage_on_hurt),
                Value::Bool(equip_on_interact),
                Value::Bool(shear),
                Value::Optional(shear_sound),
            ] = fields.as_ref()
            else {
                return None;
            };
            let accepts = match allowed.as_deref() {
                None => true,
                Some(Value::RegistryTag(tag)) => tagged(tag),
                Some(Value::RegistryList(ids)) => ids.iter().any(|v| {
                    is(&|wearer| matches!(v, Value::VarInt(id) if *id == i32::from(wearer.0)))
                }),
                _ => false,
            };
            accepts.then(|| Wearable {
                equip_on_interact: *equip_on_interact,
                swappable: *swappable,
                damage_on_hurt: *damage_on_hurt,
                shear: if *shear {
                    match shear_sound.as_deref() {
                        Some(Value::VarInt(id)) => Some(SoundEventId((id - 1) as u16)),
                        _ => SoundEventId::from_name("minecraft:item.shears.snip"),
                    }
                } else {
                    None
                },
                sound: match sound.as_deref() {
                    Some(Value::VarInt(id)) => Some(SoundEventId((id - 1) as u16)),
                    _ => None,
                },
            })
        }
        _ => None,
    }
}

pub(crate) fn player_wearable(stack: &ItemStack) -> Option<Wearable> {
    wearable(stack, EntityTypeId::from_name("minecraft:player").unwrap())
}

impl Inventory {
    pub(crate) fn equip(&mut self, hand: usize) -> bool {
        let held = self.slot(hand).clone();
        let target = match equipment_slot(&held) {
            Some(EquipmentSlot::Offhand) => OFF_HAND,
            Some(EquipmentSlot::Mainhand) => HOTBAR.start + self.selected(),
            _ => match armour_slot(&held) {
                Some(slot) => slot,
                None => return false,
            },
        };
        let previous = self.slot(target).clone();
        if same_kind(&held, &previous) || !self.inner.can_take(target) {
            return false;
        }
        self.set_slot(target, held.with_count(1));
        if held.count() == 1 {
            if !self.creative() || !previous.is_empty() {
                self.set_slot(hand, previous);
            }
        } else {
            if !self.creative() {
                self.set_slot(hand, held.with_count(held.count() - 1));
            }
            if !previous.is_empty() {
                self.add_or_throw(previous);
            }
        }
        true
    }
}

/// Whether something worn in `slot` can carry its wearer through the air.
pub fn glides(wings: &ItemStack, slot: EquipmentSlot) -> bool {
    if wings.is_empty() {
        return false;
    }
    let glider = match enchantments::component(wings, "minecraft:glider") {
        Some(patch) => patch.is_some(),
        None => wings.item().name() == "minecraft:elytra",
    };
    glider
        && equipment_slot(wings) == Some(slot)
        && tool_damage(wings).is_none_or(|(wear, max)| wear.saturating_add(1) < max)
}
