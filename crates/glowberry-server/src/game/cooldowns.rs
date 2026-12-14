//! The four stock cooldowns fit inline. Only custom groups or extra entries
//! need storage, which is released when the last timer expires.
use glowberry_data::{ItemId, food};
use glowberry_protocol::{
    item::{Component, ComponentValue as V, ItemStack},
    packets::play::Cooldown,
};

use super::Player;
use crate::enchantments::component;

pub(super) enum Cooldowns {
    Inline([Option<(ItemId, std::num::NonZeroU16)>; 4]),
    Extended(Vec<(Box<str>, u16)>),
}

impl Default for Cooldowns {
    fn default() -> Self {
        Self::Inline([None; 4])
    }
}

pub(super) fn settings(stack: &ItemStack) -> (&str, u16) {
    let item = stack.item();
    let (ticks, group) = match component(stack, "minecraft:use_cooldown") {
        None => food::cooldown(item),
        Some(Some(Component::Other(V::Record(fields)))) => {
            let [V::Float(seconds), V::Optional(group)] = fields.as_ref() else {
                return (item.name(), 0);
            };
            let name = match group.as_deref() {
                Some(V::String(name)) => Some(name.as_ref()),
                _ => None,
            };
            ((f32::from_bits(*seconds) * 20.) as u16, name)
        }
        _ => (0, None),
    };
    (group.unwrap_or(item.name()), ticks)
}

impl Cooldowns {
    pub(super) fn remaining(&self, group: &str) -> u16 {
        match self {
            Self::Inline(slots) => slots
                .iter()
                .flatten()
                .find(|(id, _)| id.name() == group)
                .map_or(0, |(_, n)| n.get()),
            Self::Extended(list) => list
                .iter()
                .find(|(key, _)| &**key == group)
                .map_or(0, |(_, n)| *n),
        }
    }

    pub(super) fn blocks(&self, stack: &ItemStack) -> bool {
        self.remaining(settings(stack).0) != 0
    }

    fn set(&mut self, group: &str, ticks: std::num::NonZeroU16) {
        if let Self::Inline(slots) = self {
            if let Some(id) = ItemId::from_name(group)
                && let Some(i) = slots
                    .iter()
                    .position(|s| s.is_some_and(|(key, _)| key == id))
                    .or_else(|| slots.iter().position(Option::is_none))
            {
                slots[i] = Some((id, ticks));
                return;
            }
            *self = Self::Extended(
                slots
                    .iter()
                    .flatten()
                    .map(|(id, n)| (id.name().into(), n.get()))
                    .collect(),
            );
        }
        if let Self::Extended(list) = self {
            if let Some((_, n)) = list.iter_mut().find(|(key, _)| &**key == group) {
                *n = ticks.get();
            } else {
                list.push((group.into(), ticks.get()));
            }
        }
    }

    fn tick(&mut self, expired: impl Fn(&str)) {
        match self {
            Self::Inline(slots) => {
                for slot in slots {
                    let Some((id, n)) = *slot else { continue };
                    *slot = std::num::NonZeroU16::new(n.get() - 1).map(|n| (id, n));
                    if slot.is_none() {
                        expired(id.name());
                    }
                }
            }
            Self::Extended(list) => {
                list.retain_mut(|(key, n)| {
                    *n -= 1;
                    if *n == 0 {
                        expired(key);
                    }
                    *n != 0
                });
                if list.is_empty() {
                    *self = Self::default();
                }
            }
        }
    }
}

impl Player {
    pub(super) fn start_cooldown(&mut self, group: &str, ticks: u16) {
        if let Some(n) = std::num::NonZeroU16::new(ticks) {
            self.cooldowns.set(group, n);
            self.send(&Cooldown {
                group,
                ticks: ticks.into(),
            });
        }
    }

    pub(super) fn tick_cooldowns(&mut self) {
        let mut timers = std::mem::take(&mut self.cooldowns);
        timers.tick(|group| self.send(&Cooldown { group, ticks: 0 }));
        self.cooldowns = timers;
    }
}
