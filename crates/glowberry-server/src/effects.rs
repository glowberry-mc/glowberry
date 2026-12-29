//! Active effects, including the weaker instances that continue counting down underneath.

use glowberry_data::{StaticRegistry, attribute};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::{item::ComponentValue, packets::play::UpdateMobEffect};
use smallvec::SmallVec;

use crate::vitals::DamageKind;

const KEY: &str = "active_effects";
const AMBIENT: u8 = 1;
const PARTICLES: u8 = 2;
const ICON: u8 = 4;
// An effect in the fact table supplies at most one attribute. A command
// can take that modifier away without ending or hiding the effect.
const REMOVED: u8 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectId(pub u8);

impl EffectId {
    pub fn named(name: &str) -> Option<Self> {
        Some(Self(Self::registry().id_of(name)?.try_into().ok()?))
    }

    pub fn name(self) -> &'static str {
        Self::registry().entries[usize::from(self.0)]
    }

    pub fn instant(self) -> bool {
        matches!(
            self.name(),
            "minecraft:instant_health" | "minecraft:instant_damage" | "minecraft:saturation"
        )
    }

    pub fn registry() -> &'static StaticRegistry {
        StaticRegistry::get("minecraft:mob_effect").expect("vanilla effect registry")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Effect {
    pub id: EffectId,
    pub duration: i32,
    pub amplifier: u8,
    flags: u8,
    hidden: Option<Box<Self>>,
}

impl Effect {
    pub fn new(id: EffectId, duration: i32, amplifier: u8, visible: bool) -> Self {
        Self {
            id,
            duration,
            amplifier,
            flags: if visible { PARTICLES | ICON } else { 0 },
            hidden: None,
        }
    }

    /// Ambient effect refreshed by a beacon or conduit.
    pub fn area(id: EffectId, duration: i32, amplifier: u8) -> Self {
        Self {
            flags: AMBIENT | PARTICLES | ICON,
            ..Self::new(id, duration, amplifier, true)
        }
    }

    pub fn bad_omen(level: u8) -> Self {
        Self::omen("minecraft:bad_omen", 120_000, level)
    }

    pub fn omen(name: &str, duration: i32, level: u8) -> Self {
        Self::icon_only(name, duration, level)
    }

    pub fn icon_only(name: &str, duration: i32, level: u8) -> Self {
        Self {
            flags: ICON,
            ..Self::new(EffectId::named(name).unwrap(), duration, level, false)
        }
    }

    pub fn ambient(&self) -> bool {
        self.flags & AMBIENT != 0
    }

    pub fn visible(&self) -> bool {
        self.flags & PARTICLES != 0
    }

    pub fn colour(&self) -> Option<i32> {
        if !self.visible() {
            return None;
        }
        Some(match self.id.name() {
            "minecraft:freezing" => 0x9eeeee,
            "minecraft:absorption" => 0x2552a5,
            "minecraft:bad_omen" => 0x0b6138,
            "minecraft:blindness" => 0x1f1f23,
            "minecraft:breath_of_the_nautilus" => 0x00ffee,
            "minecraft:conduit_power" => 0x1dc2d1,
            "minecraft:darkness" => 0x292721,
            "minecraft:dolphins_grace" => 0x88a3be,
            "minecraft:fire_resistance" => 0xff9900,
            "minecraft:glowing" => 0x94a061,
            "minecraft:haste" => 0xd9c043,
            "minecraft:health_boost" => 0xf87d23,
            "minecraft:hero_of_the_village" => 0x44ff44,
            "minecraft:hunger" => 0x587653,
            "minecraft:infested" => 0x8c9b8c,
            "minecraft:instant_damage" => 0xa9656a,
            "minecraft:instant_health" => 0xf82423,
            "minecraft:invisibility" => 0xf6f6f6,
            "minecraft:jump_boost" => 0xfdff84,
            "minecraft:levitation" => 0xceffff,
            "minecraft:luck" => 0x59c106,
            "minecraft:mining_fatigue" => 0x4a4217,
            "minecraft:nausea" => 0x551d4a,
            "minecraft:night_vision" => 0xc2ff66,
            "minecraft:oozing" => 0x99ffa3,
            "minecraft:poison" => 0x87a363,
            "minecraft:regeneration" => 0xcd5cab,
            "minecraft:resistance" => 0x9146f0,
            "minecraft:saturation" => 0xf82423,
            "minecraft:slow_falling" => 0xf3cfb9,
            "minecraft:slowness" => 0x8bafe0,
            "minecraft:speed" => 0x33ebff,
            "minecraft:strength" => 0xffc700,
            "minecraft:unluck" => 0xc0a44d,
            "minecraft:water_breathing" => 0x98dac0,
            "minecraft:weakness" => 0x484d48,
            "minecraft:weaving" => 0x78695a,
            "minecraft:wind_charged" => 0xbdc9ff,
            "minecraft:wither" => 0x736156,
            _ => return None,
        })
    }

    pub fn packet(&self, entity_id: i32, blend: bool) -> UpdateMobEffect {
        UpdateMobEffect {
            entity_id,
            effect_id: i32::from(self.id.0),
            amplifier: self.amplifier,
            duration: self.duration,
            flags: self.flags & !REMOVED | if blend { 8 } else { 0 },
        }
    }

    fn longer_than(&self, other: &Self) -> bool {
        other.duration != -1 && (self.duration == -1 || self.duration > other.duration)
    }

    fn merge(&mut self, incoming: Self) -> bool {
        let mut changed = false;
        if incoming.amplifier > self.amplifier {
            if self.longer_than(&incoming) {
                let snapshot = Self {
                    hidden: self.hidden.take(),
                    ..self.clone()
                };
                self.hidden = Some(Box::new(snapshot));
            }
            self.amplifier = incoming.amplifier;
            self.duration = incoming.duration;
            changed = true;
        } else if incoming.longer_than(self) {
            if incoming.amplifier == self.amplifier {
                self.duration = incoming.duration;
                changed = true;
            } else if let Some(hidden) = &mut self.hidden {
                hidden.merge(incoming.clone());
            } else {
                self.hidden = Some(Box::new(incoming.clone()));
            }
        }
        let flags = if changed || incoming.flags & AMBIENT == 0 {
            incoming.flags
        } else {
            // A shorter ambient dose leaves a longer ordinary effect as it was.
            (incoming.flags & !AMBIENT) | (self.flags & AMBIENT)
        };
        changed |= self.flags & !REMOVED != flags;
        if changed {
            self.flags = flags;
        }
        changed
    }

    fn count_down(&mut self) {
        if self.duration > 0 {
            self.duration -= 1;
        }
        if let Some(hidden) = &mut self.hidden {
            hidden.count_down();
        }
    }

    pub(crate) fn from_nbt(id: EffectId, nbt: &Compound) -> Self {
        let particles = nbt.bool("show_particles").unwrap_or(true);
        let icon = nbt.bool("show_icon").unwrap_or(particles);
        Self {
            id,
            duration: nbt.int("duration").unwrap_or_default(),
            amplifier: match nbt.get("amplifier") {
                Some(&Tag::Byte(level)) => level as u8,
                _ => nbt.int("amplifier").unwrap_or_default().clamp(0, 255) as u8,
            },
            flags: u8::from(nbt.bool("ambient").unwrap_or(false))
                | (u8::from(particles) << 1)
                | (u8::from(icon) << 2),
            hidden: nbt
                .compound("hidden_effect")
                .map(|details| Box::new(Self::from_nbt(id, details))),
        }
    }

    fn details_nbt(&self) -> Compound {
        let mut nbt = Compound::new().with("show_icon", self.flags & ICON != 0);
        if self.amplifier != 0 {
            nbt.insert("amplifier", Tag::Byte(self.amplifier as i8));
        }
        if self.duration != 0 {
            nbt.insert("duration", self.duration);
        }
        if self.ambient() {
            nbt.insert("ambient", true);
        }
        if !self.visible() {
            nbt.insert("show_particles", false);
        }
        if let Some(hidden) = &self.hidden {
            nbt.insert("hidden_effect", hidden.details_nbt());
        }
        nbt
    }

    pub fn from_component(value: &ComponentValue) -> Option<Self> {
        use ComponentValue as V;
        let V::Record(fields) = value else {
            return None;
        };
        let [V::VarInt(id), details] = fields.as_ref() else {
            return None;
        };
        let id = EffectId((*id).try_into().ok()?);
        Self::component_details(id, details)
    }

    fn component_details(id: EffectId, value: &ComponentValue) -> Option<Self> {
        use ComponentValue as V;
        let V::Record(fields) = value else {
            return None;
        };
        let [
            V::VarInt(amplifier),
            V::VarInt(duration),
            V::Bool(ambient),
            V::Bool(particles),
            V::Bool(icon),
            V::Optional(hidden),
        ] = fields.as_ref()
        else {
            return None;
        };
        Some(Self {
            id,
            duration: *duration,
            amplifier: (*amplifier).try_into().ok()?,
            flags: u8::from(*ambient) | (u8::from(*particles) << 1) | (u8::from(*icon) << 2),
            hidden: hidden
                .as_deref()
                .and_then(|value| Self::component_details(id, value))
                .map(Box::new),
        })
    }

    pub fn action(&self, age: u64, undead: bool) -> Option<Action> {
        let time = if self.duration == -1 {
            age
        } else {
            self.duration as u64
        };
        let level = f32::from(self.amplifier) + 1.0;
        let interval = |ticks: u64| {
            time % ticks
                .checked_shr(u32::from(self.amplifier))
                .unwrap_or(0)
                .max(1)
                == 0
        };
        match self.id.name() {
            "minecraft:regeneration" if interval(50) => Some(Action::Heal(1.0)),
            "minecraft:poison" if interval(25) => Some(Action::Poison),
            "minecraft:freezing" => Some(Action::Freeze),
            "minecraft:wither" if interval(40) => Some(Action::Hurt(DamageKind::Wither, 1.0)),
            "minecraft:hunger" => Some(Action::Exhaust(0.005 * level)),
            "minecraft:saturation" => Some(Action::Saturate(level as i32)),
            "minecraft:instant_health" | "minecraft:instant_damage" => {
                let heal = (self.id.name() == "minecraft:instant_health") != undead;
                let base: i32 = if heal { 4 } else { 6 };
                let amount = base.wrapping_shl(u32::from(self.amplifier)).max(0) as f32;
                if heal {
                    Some(Action::Heal(amount))
                } else {
                    Some(Action::Hurt(DamageKind::Magic, amount))
                }
            }
            _ => None,
        }
    }

    pub fn instant(&self) -> bool {
        self.id.instant()
    }
}

#[derive(Clone, Copy)]
pub enum Action {
    Heal(f32),
    Hurt(DamageKind, f32),
    Poison,
    Freeze,
    Exhaust(f32),
    Saturate(i32),
}

pub enum Change {
    Updated(UpdateMobEffect),
    Resend(UpdateMobEffect),
    Removed { id: EffectId, modifier: bool },
}

#[derive(Clone, Debug, Default)]
pub struct Effects(Option<Box<Active>>);

#[derive(Clone, Debug, Default)]
struct Active {
    effects: SmallVec<[Effect; 2]>,
    absorption: f32,
    location_groups: u8,
    flower_ticks: u8,
    location_speed: f32,
    location_efficiency: f32,
    body_scale: f32,
    // Commands change stacks straight away, but modifiers last until the next turn.
    previous_gear: Option<Box<Compound>>,
    // Only allocated after removing a modifier from an equipped item.
    removed: Option<Box<SmallVec<[Removed; 1]>>>,
}

#[derive(Clone, Debug)]
pub(crate) struct Removed {
    // A /data edit leaves the replacement active until the next turn.
    slot: Option<u8>,
    pub attribute: &'static str,
    pub id: Box<str>,
}

impl Effects {
    // Keep the scale with the sparse status attributes so computing a
    // bounding box never has to search the saved attribute list. Zero is
    // outside the scale range and denotes the ordinary size.
    pub fn body_scale(&self) -> f32 {
        match self.0.as_ref().map(|active| active.body_scale) {
            None | Some(0.) => 1.,
            Some(scale) => scale,
        }
    }

    pub fn set_body_scale(&mut self, scale: f32) {
        if scale != 1. {
            self.0.get_or_insert_with(Default::default).body_scale = scale;
        } else if let Some(active) = self.0.as_mut() {
            active.body_scale = 0.;
            self.trim();
        }
    }

    // Growth, the flower and courtship can all run at once after an age edit.
    // The flower only needs this storage during its forty ticks of particles.
    pub fn flower_ticks(&self) -> u8 {
        self.0.as_ref().map_or(0, |active| active.flower_ticks)
    }

    pub fn set_flower_ticks(&mut self, ticks: u8) {
        if ticks != 0 {
            self.0.get_or_insert_with(Default::default).flower_ticks = ticks;
        } else if let Some(active) = self.0.as_mut() {
            active.flower_ticks = 0;
            self.trim();
        }
    }

    // Transient equipment attributes share the optional status storage.
    // Milk and status expiry must leave an active location group alone.
    pub fn location_groups(&self) -> u8 {
        self.0.as_ref().map_or(0, |active| active.location_groups)
    }

    pub fn location_speed(&self) -> f32 {
        self.0.as_ref().map_or(0., |active| active.location_speed)
    }

    pub fn location_efficiency(&self) -> f32 {
        self.0
            .as_ref()
            .map_or(0., |active| active.location_efficiency)
    }

    pub fn set_location(&mut self, groups: u8, speed: f32, efficiency: f32) {
        if groups == 0 && self.location_groups() == 0 {
            return;
        }
        let active = self.0.get_or_insert_with(Default::default);
        active.location_groups = groups;
        active.location_speed = speed;
        active.location_efficiency = efficiency;
        self.trim();
    }

    pub fn load(nbt: &Compound) -> Self {
        let mut active = Active::default();
        for effect in nbt
            .list(KEY)
            .unwrap_or_default()
            .iter()
            .filter_map(Tag::as_compound)
        {
            if let Some(id) = effect.str("id").and_then(EffectId::named) {
                active.effects.push(Effect::from_nbt(id, effect));
            }
        }
        active.absorption = nbt.float("AbsorptionAmount").unwrap_or_default().max(0.0);
        Self((!active.effects.is_empty() || active.absorption > 0.0).then(|| Box::new(active)))
    }

    /// An NBT edit only replaces the saved effects and absorption. The
    /// scale and equipment modifiers still belong to the live entity.
    pub fn edit_saved(&mut self, replacement: Self) {
        let Some(active) = self.0.as_mut() else {
            *self = replacement;
            return;
        };
        let edited = replacement.0.map(|a| *a).unwrap_or_default();
        active.effects = edited.effects;
        active.absorption = edited.absorption;
        self.trim();
    }

    /// Drops what belongs to the old body when a mob turns into another. Its
    /// attributes stay behind, so its scale and removed modifiers do too.
    pub fn leave_body(&mut self) {
        let Some(active) = self.0.as_mut() else {
            return;
        };
        active.body_scale = 0.;
        active.flower_ticks = 0;
        active.previous_gear = None;
        active.removed = None;
        for effect in &mut active.effects {
            effect.flags &= !REMOVED;
        }
        self.trim();
    }

    pub fn save(&self, nbt: &mut Compound) {
        nbt.remove(KEY);
        nbt.insert("AbsorptionAmount", self.absorption());
        if let Some(active) = &self.0
            && !active.effects.is_empty()
        {
            nbt.insert(
                KEY,
                active
                    .effects
                    .iter()
                    .map(|effect| Tag::compound(effect.details_nbt().with("id", effect.id.name())))
                    .collect::<Vec<_>>(),
            );
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Effect> {
        self.0.iter().flat_map(|active| &active.effects)
    }

    pub fn level(&self, name: &str) -> u16 {
        self.iter()
            .find(|effect| effect.id.name() == name)
            .map_or(0, |effect| u16::from(effect.amplifier) + 1)
    }

    pub fn shared_flags(&self) -> u8 {
        ((self.level("minecraft:invisibility") > 0) as u8) << 5
            | ((self.level("minecraft:glowing") > 0) as u8) << 6
    }

    pub fn particles(&self) -> SmallVec<[(i32, Option<u32>); 4]> {
        let registry =
            StaticRegistry::get("minecraft:particle_type").expect("vanilla particle registry");
        self.iter()
            .filter(|effect| effect.visible())
            .filter_map(|effect| {
                // A few have a particle of their own in place of a coloured swirl.
                let own = match effect.id.name() {
                    "minecraft:oozing" => Some("minecraft:item_slime"),
                    "minecraft:weaving" => Some("minecraft:item_cobweb"),
                    "minecraft:wind_charged" => Some("minecraft:small_gust"),
                    name @ ("minecraft:freezing"
                    | "minecraft:infested"
                    | "minecraft:raid_omen"
                    | "minecraft:trial_omen") => Some(name),
                    _ => None,
                };
                if let Some(own) = own {
                    return Some((registry.id_of(own)? as i32, None));
                }
                let colour = effect.colour()? as u32;
                let alpha = if effect.ambient() { 38 } else { 255 };
                Some((
                    glowberry_data::EFFECT_PARTICLE,
                    Some((alpha << 24) | colour),
                ))
            })
            .collect()
    }

    pub fn ambient_particles(&self) -> bool {
        let mut visible = self.iter().filter(|effect| effect.visible()).peekable();
        visible.peek().is_some() && visible.all(Effect::ambient)
    }

    pub fn add(&mut self, entity_id: i32, effect: Effect) -> Option<UpdateMobEffect> {
        let absorption = effect.id.name() == "minecraft:absorption";
        let active = self.0.get_or_insert_with(Default::default);
        let packet = if let Some(current) = active
            .effects
            .iter_mut()
            .find(|current| current.id == effect.id)
        {
            current
                .merge(effect)
                .then(|| current.packet(entity_id, false))
        } else {
            let packet = effect.packet(entity_id, true);
            active.effects.push(effect);
            Some(packet)
        };
        if absorption && packet.is_some() {
            let after = self.absorption_cap(0.);
            let active = self.0.as_mut().expect("absorption effect added");
            active.absorption = active.absorption.max(after);
        }
        packet
    }

    pub fn clear(&mut self, id: Option<EffectId>) -> SmallVec<[(EffectId, bool); 4]> {
        let Some(active) = &mut self.0 else {
            return SmallVec::new();
        };
        let mut removed = SmallVec::new();
        active.effects.retain(|effect| {
            if id.is_none_or(|id| id == effect.id) {
                removed.push((effect.id, effect.flags & REMOVED == 0));
                false
            } else {
                true
            }
        });
        self.trim();
        removed
    }

    pub fn tick(&mut self, entity_id: i32) -> SmallVec<[Change; 4]> {
        let Some(active) = &mut self.0 else {
            return SmallVec::new();
        };
        let mut changes = SmallVec::new();
        let spent = active.absorption <= 0.0;
        active.effects.retain_mut(|effect| {
            // Absorption goes with the last of its hearts.
            if spent && effect.id.name() == "minecraft:absorption" {
                changes.push(Change::Removed {
                    id: effect.id,
                    modifier: effect.flags & REMOVED == 0,
                });
                return false;
            }
            effect.count_down();
            if effect.duration == 0
                && let Some(hidden) = effect.hidden.take()
            {
                *effect = *hidden;
                effect.flags &= !REMOVED;
                if effect.duration != 0 {
                    changes.push(Change::Updated(effect.packet(entity_id, false)));
                }
            }
            if effect.duration == -1 || effect.duration > 0 {
                // A dose uncovered on the boundary gets both packets.
                if effect.duration % 600 == 0 {
                    changes.push(Change::Resend(effect.packet(entity_id, false)));
                }
                true
            } else {
                changes.push(Change::Removed {
                    id: effect.id,
                    modifier: effect.flags & REMOVED == 0,
                });
                false
            }
        });
        if !changes.is_empty() {
            self.trim();
        }
        changes
    }

    /// Gives the memory back once nothing is left.
    fn trim(&mut self) {
        if self.0.as_ref().is_some_and(|active| {
            active.effects.is_empty()
                && active.absorption == 0.
                && active.flower_ticks == 0
                && active.location_groups == 0
                && active.body_scale == 0.
                && active.previous_gear.is_none()
                && active.removed.is_none()
        }) {
            self.0 = None;
        }
    }

    pub fn limit_absorption(&mut self, most: f32) {
        if let Some(active) = &mut self.0 {
            active.absorption = active.absorption.min(most);
            self.trim();
        }
    }

    pub fn absorption(&self) -> f32 {
        self.0.as_ref().map_or(0.0, |active| active.absorption)
    }

    /// What is left of a hit. A hit also brings the absorption down to `most`.
    pub fn absorb(&mut self, damage: f32, most: f32) -> f32 {
        let absorbed = damage.min(self.absorption());
        if absorbed > 0.0
            && let Some(active) = &mut self.0
        {
            active.absorption -= absorbed;
            self.limit_absorption(most);
        }
        damage - absorbed
    }

    pub fn resistance(&self, source: &str) -> f32 {
        if DamageKind::named(source).is_some_and(|kind| {
            kind.has(glowberry_data::tags::damage_type::BYPASSES_RESISTANCE)
                || kind.has(glowberry_data::tags::damage_type::BYPASSES_EFFECTS)
        }) {
            return 1.0;
        }
        1.0 - f32::from(self.level("minecraft:resistance").min(5)) * 0.2
    }

    pub fn remove_effect_modifier(&mut self, attribute: u16, id: &str) -> bool {
        let Some(active) = self.0.as_mut() else {
            return false;
        };
        let Some(row) = glowberry_data::EFFECT_MODIFIERS
            .iter()
            .find(|row| row.attribute == attribute && row.id == id)
        else {
            return false;
        };
        let Some(effect) = active
            .effects
            .iter_mut()
            .find(|e| e.id.0 == row.effect && e.flags & REMOVED == 0)
        else {
            return false;
        };
        effect.flags |= REMOVED;
        true
    }

    pub fn remove_gear_modifier(&mut self, slot: usize, attribute: &'static str, id: &str) {
        self.0
            .get_or_insert_default()
            .removed
            .get_or_insert_default()
            .push(Removed {
                slot: Some(u8::try_from(slot).expect("equipment slot")),
                attribute,
                id: id.into(),
            });
    }

    pub(crate) fn remember_gear(&mut self, gear: Option<&Compound>) {
        self.0
            .get_or_insert_default()
            .previous_gear
            .get_or_insert_with(|| Box::new(gear.cloned().unwrap_or_default()));
    }

    pub(crate) fn previous_gear(&self) -> Option<&Compound> {
        self.0.as_ref()?.previous_gear.as_deref()
    }

    /// A break removes the old modifiers even if another slot is awaiting a turn.
    pub(crate) fn break_gear(&mut self, name: &str) {
        if let Some(gear) = self.0.as_mut().and_then(|e| e.previous_gear.as_mut()) {
            gear.remove(name);
        }
    }

    pub(crate) fn apply_gear(&mut self) {
        if let Some(active) = &mut self.0
            && active.previous_gear.take().is_some()
        {
            self.trim();
        }
    }

    pub fn has_removed_gear(&self) -> bool {
        self.0.as_ref().is_some_and(|a| a.removed.is_some())
    }

    pub fn gear_removed(&self, attribute: &str, id: Option<&str>) -> bool {
        self.0
            .as_ref()
            .and_then(|a| a.removed.as_ref())
            .is_some_and(|list| {
                list.iter()
                    .any(|m| m.attribute == attribute && id.is_none_or(|id| id == &*m.id))
            })
    }

    /// Unequipping also takes off any command replacement with the same id.
    pub(crate) fn gear_changed(&mut self, slot: usize) -> SmallVec<[Removed; 1]> {
        self.take_gear(Some(u8::try_from(slot).expect("equipment slot")))
    }

    pub(crate) fn edit_gear(&mut self, slot: usize) {
        if let Some(list) = self.0.as_mut().and_then(|a| a.removed.as_mut()) {
            for entry in list.iter_mut() {
                if entry.slot.map(usize::from) == Some(slot) {
                    entry.slot = None;
                }
            }
        }
    }

    pub(crate) fn take_gear(&mut self, slot: Option<u8>) -> SmallVec<[Removed; 1]> {
        let mut taken = SmallVec::new();
        let Some(active) = self.0.as_mut() else {
            return taken;
        };
        let Some(list) = active.removed.as_mut() else {
            return taken;
        };
        let mut i = 0;
        while i < list.len() {
            if list[i].slot == slot {
                taken.push(list.remove(i));
            } else {
                i += 1;
            }
        }
        if list.is_empty() {
            active.removed = None;
            self.trim();
        }
        taken
    }

    pub fn modifiers<'a>(
        &self,
        attribute: u16,
    ) -> impl Iterator<Item = glowberry_protocol::packets::play::AttributeModifier<'a>> + '_ {
        self.iter()
            .filter(|effect| effect.flags & REMOVED == 0)
            .flat_map(move |effect| {
                glowberry_data::EFFECT_MODIFIERS
                    .iter()
                    .filter(move |row| row.effect == effect.id.0 && row.attribute == attribute)
                    .map(
                        move |row| glowberry_protocol::packets::play::AttributeModifier {
                            id: row.id,
                            operation: row.operation,
                            amount: f64::from(row.amount) * (1.0 + f64::from(effect.amplifier)),
                        },
                    )
            })
    }

    /// Effect modifiers are transient. Rebuild them from the active layer
    /// so a hidden dose never stacks with its replacement or survives milk.
    fn attribute(&self, id: u16, base: f64) -> f64 {
        if self.0.is_none() {
            return base;
        }
        let (mut sum, mut relative, mut multiplier) = (base, 0., 1.);
        for modifier in self.modifiers(id) {
            match modifier.operation {
                0 => sum += modifier.amount,
                1 => relative += modifier.amount,
                _ => multiplier *= 1. + modifier.amount,
            }
        }
        sum * (1. + relative) * multiplier
    }

    pub fn health_with_boost(&self, base: f64) -> f64 {
        self.attribute(attribute::MAX_HEALTH, base)
    }

    pub fn player_max_health(&self) -> f32 {
        self.health_with_boost(f64::from(crate::vitals::MAX_HEALTH))
            .clamp(1., 1024.) as f32
    }

    pub fn absorption_cap(&self, base: f64) -> f32 {
        self.attribute(attribute::MAX_ABSORPTION, base)
            .clamp(0., 2048.) as f32
    }

    pub fn attack_modifier(&self) -> f32 {
        self.attribute(attribute::ATTACK_DAMAGE, 0.) as f32
    }

    pub fn luck(&self) -> f32 {
        self.attribute(attribute::LUCK, 0.).clamp(-1024., 1024.) as f32
    }

    pub fn breathes_underwater(&self) -> bool {
        self.level("minecraft:water_breathing") > 0 || self.level("minecraft:conduit_power") > 0
    }

    pub fn attack_speed_multiplier(&self) -> f32 {
        self.attribute(attribute::ATTACK_SPEED, 1.).max(0.) as f32
    }

    pub fn web_motion(&self, [x, y, z]: [f64; 3]) -> [f64; 3] {
        if self.level("minecraft:weaving") > 0 {
            [x * 0.5, y * 0.25, z * 0.5]
        } else {
            [x * 0.25, y * f64::from(0.05_f32), z * 0.25]
        }
    }

    pub fn move_multiplier(&self) -> f64 {
        self.attribute(attribute::MOVEMENT_SPEED, 1.).max(0.)
    }
}

pub const FULLY_FROZEN: u8 = 140;

pub fn freezing_slowdown(ticks: u8) -> f64 {
    f64::from(-0.05 * (f32::from(ticks) / f32::from(FULLY_FROZEN)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn longer_weaker_effect_ticks_underneath_and_survives_save() {
        let speed = EffectId::named("minecraft:speed").unwrap();
        let mut effects = Effects::default();
        effects.add(3, Effect::new(speed, 80, 0, true));
        effects.add(3, Effect::new(speed, 2, 1, false));
        let mut nbt = Compound::new();
        effects.save(&mut nbt);
        let mut restored = Effects::load(&nbt);
        assert!(restored.tick(3).is_empty());
        let changes = restored.tick(3);
        assert!(
            matches!(&changes[..], [Change::Updated(p)] if p.duration == 78 && p.amplifier == 0 && p.flags == 6)
        );
    }
}
