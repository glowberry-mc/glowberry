//! Turning a live entity into what a command has made of its saved data.
//!
//! The data goes through the same decoding as a load. The entity stays the
//! one it was: only what the command changed is taken from the decoded copy,
//! so its network id, riders, route and timers all carry on.

use std::sync::Arc;

use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::item::ItemStack;

use super::{
    ARROWS, BOATS, BOBBERS, CARTS, CLOUDS, CRYSTALS, CUSHIONS, EYES, Entities, FALLING_BLOCKS,
    FANGS, FIREBALLS, FRAMES, ICE_BALLS, ITEMS, LARGE_FIREBALLS, OMINOUS_ITEMS, ORBS, PAINTINGS,
    PROPS, STANDS, Slot, TNT, WIND_CHARGES, attributes,
    fireball::Payload,
    mob::{
        Mob, MobRegistry,
        villager::{Places, Villager},
    },
    painting::Variant,
    prop,
    riding::LeadTarget,
    saved::{self, StoredEntity},
    stand::Stand,
};

/// Copies each field the edit changed.
macro_rules! take {
    ($live:expr, $old:expr, $new:expr; $($field:ident),* $(,)?) => {
        $(if $old.$field != $new.$field {
            $live.$field = $new.$field;
        })*
    };
}

/// What stays as it was when an edit leaves it out. Anything else goes back
/// to what a new one has.
const KEPT: [&str; 4] = ["Inventory", "Pose", "variant", "sound_variant"];

/// What an edit did to an entity.
pub enum Edited {
    /// Nothing is left of it, such as an item that lost its stack.
    Gone,
    /// It was put at a place that is no number, so the command fails.
    Lost,
    /// It carries on, `moved` if it is somewhere else or facing another way.
    /// `lead` is what it is now tied to, if that changed.
    Kept {
        moved: bool,
        lead: Option<Option<LeadTarget>>,
    },
}

impl Entities {
    /// Has an entity take on its saved data as `edited`. Its id, UUID and
    /// riders are never changed this way. A value it can't make sense of
    /// goes back to what it would be without one, or stays as it was.
    pub(crate) fn rewrite(
        &mut self,
        slot: Slot,
        mut edited: Compound,
        mobs: &MobRegistry,
        now: i64,
    ) -> Option<Edited> {
        // A part advertises the owner's type, but decoding it as that mob
        // would apply a mob edit to a prop slot.
        if slot.pool() == PROPS && self.prop(slot).is_part() {
            return None;
        }
        let mut before = self.snapshot_data(slot)?;
        before.remove("Passengers");
        before.insert("id", self.saved_fields(slot).0);
        let tied = self.leash(slot).is_some();
        let lead =
            (tied && before.get("leash") != edited.get("leash")).then(|| LeadTarget::read(&edited));
        for key in ["id", "UUID", "leash"] {
            match before.get(key) {
                Some(kept) => edited.insert(key, kept.clone()),
                None => edited.remove(key),
            };
        }
        edited.remove("Passengers");
        for key in KEPT {
            if let Some(value) = before.get(key).filter(|_| !edited.contains(key)) {
                edited.insert(key, value.clone());
            }
        }
        // Once lit it can't be put out.
        if before.bool("ignited") == Some(true) {
            edited.insert("ignited", true);
        }
        let air = match slot.is_mob() {
            true => self.mob(slot).ty.hooks.swimmer.map_or(300, |s| s.air),
            false => 300,
        };
        if !edited.contains("Air") {
            edited.insert("Air", air);
        }
        if slot.pool() == PROPS {
            let prop = self.prop(slot);
            prop::forget(prop.name(), &mut edited, prop.extra.as_deref());
        } else if slot.is_mob() {
            let mob = self.mob(slot);
            if let Some(tidy) = mob.ty.hooks.tidy {
                tidy(&mut edited, mob.extra.as_deref());
            }
        }
        if slot.pool() == CARTS && self.cart(slot).kind == super::cart::Kind::Spawner {
            crate::game::edit_spawner(&mut edited, &before);
        }
        tidy(&mut edited, &before);
        if before.get("attributes") != edited.get("attributes") {
            let list = attributes::merged(&before, &edited, |name| match slot.pool() {
                STANDS => Stand::default_attribute(name).is_some(),
                _ => slot.is_mob() && self.mob(slot).default_attribute(name).is_some(),
            });
            match list.is_empty() {
                true => edited.remove("attributes"),
                false => edited.insert("attributes", list),
            };
        }
        let nowhere = |nbt: &Compound| {
            let pos = nbt.list("Pos").unwrap_or_default();
            pos.iter().any(|n| n.as_double().is_some_and(f64::is_nan))
        };
        let lost = nowhere(&edited);
        if lost {
            if slot.pool() == PROPS {
                let prop = self.prop(slot);
                let place = prop.pos;
                let read = saved::read_prop(&edited, prop.velocity(), prop.rotation)?;
                self.prop_mut(slot).become_lost(read);
                self.refile(slot, place);
                return Some(Edited::Lost);
            }
            // A failed load has already read these fields. Keep a finite
            // position for movement, chunk lookup and outgoing packets.
            let mut partial = before.clone();
            for key in [
                "Motion",
                "Rotation",
                "Air",
                "Fire",
                "fall_distance",
                "OnGround",
                "PortalCooldown",
                "Invulnerable",
            ] {
                if let Some(value) = edited.remove(key) {
                    partial.insert(key, value);
                }
            }
            edited = partial;
        }
        if nowhere(&before)
            && let Some(pos) = edited.get("Pos")
        {
            before.insert("Pos", pos.clone());
        }
        for (key, sound) in [("variant", false), ("sound_variant", true)] {
            let unknown = match edited.get(key) {
                Some(Tag::String(name)) if slot.is_mob() => {
                    self.mob(slot).ty.variant_id(name, sound).is_none()
                }
                Some(value) if !sound && slot.pool() == PAINTINGS => {
                    value.as_str().and_then(Variant::named).is_none()
                }
                _ => false,
            };
            if unknown {
                match before.get(key) {
                    Some(kept) => edited.insert(key, kept.clone()),
                    None => edited.remove(key),
                };
            }
        }
        if slot.pool() == BOBBERS {
            let hook = self.bobber_mut(slot);
            let (place, facing) = (hook.pos, hook.rotation());
            hook.apply_data(edited)?;
            let moved = hook.pos != place || hook.rotation() != facing;
            self.refile(slot, place);
            return Some(if lost {
                Edited::Lost
            } else {
                Edited::Kept { moved, lead }
            });
        }
        let old = StoredEntity::read_edited(&before, mobs)?;
        if let StoredEntity::Item(_) = old
            && !edited.compound("Item").is_some_and(saved::readable_stack)
        {
            self.item_mut(slot).stack = ItemStack::EMPTY;
            self.discard(slot);
            return Some(Edited::Gone);
        }
        let new = match StoredEntity::read_edited(&edited, mobs) {
            Some(new) => new,
            None => {
                edited = salvage(&before, &edited, mobs);
                StoredEntity::read_edited(&edited, mobs)?
            }
        };
        let changed = |key: &str| before.get(key) != edited.get(key);
        let place = self.identity(slot).2;
        let facing = self.rotation(slot);
        self.adopt(slot, old, new, changed, now);
        self.refile(slot, place);
        let moved = self.identity(slot).2 != place || self.rotation(slot) != facing;
        Some(if lost {
            Edited::Lost
        } else {
            Edited::Kept { moved, lead }
        })
    }

    /// Whether it was told to ignore gravity.
    pub(crate) fn floats(&self, slot: Slot) -> bool {
        match slot.pool() {
            ITEMS => self.item(slot).saved.no_gravity,
            ORBS => self.orb(slot).saved.no_gravity,
            ARROWS => self.arrow(slot).no_gravity,
            FALLING_BLOCKS => self.falling_block(slot).no_gravity,
            FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => {
                self.fireball(slot).no_gravity
            }
            CARTS | BOATS => self.cargo(slot).saved.no_gravity,
            CLOUDS => self.cloud(slot).saved.no_gravity,
            CRYSTALS => self.crystal(slot).saved.no_gravity,
            FRAMES => self.frame(slot).saved.no_gravity,
            CUSHIONS => self.cushion(slot).saved.no_gravity,
            FANGS => self.fangs(slot).saved.no_gravity,
            PAINTINGS => self.painting(slot).saved.no_gravity,
            OMINOUS_ITEMS => self.ominous_item(slot).saved.no_gravity,
            EYES => self.eye(slot).saved.no_gravity,
            STANDS => self.stand(slot).is(super::stand::Flags::NO_GRAVITY),
            TNT | PROPS | BOBBERS => {
                let extra = self.saved_fields(slot).1;
                extra.is_some_and(|data| data.bool("NoGravity") == Some(true))
            }
            _ => self.mob(slot).flags.no_gravity(),
        }
    }

    /// The velocity of one whose viewers only hear of it now and then.
    pub(crate) fn thrown_velocity(&self, slot: Slot) -> Option<[f64; 3]> {
        Some(match slot.pool() {
            ORBS => self.orb(slot).velocity,
            ARROWS => self.arrow(slot).velocity,
            FALLING_BLOCKS => self.falling_block(slot).velocity,
            TNT => self.tnt(slot).velocity,
            FIREBALLS | LARGE_FIREBALLS | ICE_BALLS..=WIND_CHARGES => self.fireball(slot).velocity,
            CRYSTALS => self.crystal(slot).velocity,
            EYES => self.eye(slot).velocity,
            _ => return None,
        })
    }

    /// The places a villager remembers, for one that is a villager.
    pub(crate) fn villager_places(&self, slot: Slot) -> Option<Places> {
        let villager = slot.is_mob().then(|| self.mob(slot).villager())??;
        Some(villager.memories.places())
    }

    fn adopt(
        &mut self,
        slot: Slot,
        old: StoredEntity,
        new: StoredEntity,
        changed: impl Fn(&str) -> bool,
        now: i64,
    ) {
        match (old, new) {
            (StoredEntity::Item(old), StoredEntity::Item(new)) => {
                let live = self.item_mut(slot);
                take!(live, old, new; pos, vel, yaw, pitch, age, pickup_delay, on_ground, fall, thrower, owner);
                live.saved.take(&old.saved, &new.saved);
                if changed("Item") {
                    live.stack = new.stack;
                    live.sync.stack_changed = true;
                }
                live.sync.urgent = true;
            }
            (StoredEntity::Orb(old), StoredEntity::Orb(new)) => {
                let live = self.orb_mut(slot);
                take!(live, old, new; pos, velocity, rotation, points, count, age, on_ground, fall);
                live.saved.take(&old.saved, &new.saved);
            }
            (StoredEntity::Arrow(old), StoredEntity::Arrow(new)) => {
                let live = self.arrow_mut(slot);
                take!(live, old, new; portal_cooldown, owner, pos, velocity, fall, base_damage,
                    rotation, last_block, fire, fire_visible, life, shake, pierce, pickup, in_ground,
                    on_ground, critical, no_gravity, left_owner, has_been_shot);
                if ["item", "DealtDamage", "Duration"]
                    .into_iter()
                    .any(&changed)
                {
                    live.kind = new.kind;
                    live.colour = new.colour;
                    live.stack = new.stack;
                }
                if changed("weapon") {
                    live.weapon = new.weapon;
                }
                merge(&mut live.extra, &old.extra, &new.extra);
            }
            (StoredEntity::FallingBlock(old), StoredEntity::FallingBlock(new)) => {
                let live = self.falling_block_mut(slot);
                take!(live, old, new; portal_cooldown, fire, pos, velocity, rotation, state, age,
                    fall_distance, damage_per_block, max_damage, hurt_entities, drop_item,
                    cancel_drop, no_gravity, on_ground, block_entity);
                merge(&mut live.extra, &old.extra, &new.extra);
            }
            (StoredEntity::Tnt(old), StoredEntity::Tnt(new)) => {
                let live = self.tnt_mut(slot);
                take!(live, old, new; portal_cooldown, fire, pos, velocity, rotation, fuse, on_ground, fall);
                merge(&mut live.extra, &old.extra, &new.extra);
            }
            (StoredEntity::Cart(old), StoredEntity::Cart(new)) => {
                let live = self.cart_mut(slot);
                take!(live, old, new; pos, velocity, rotation, fall, on_ground, enabled, fuel,
                    push, fuse, flipped, first);
                // Changing the current mob keeps the previous implicit list.
                if live.kind == super::cart::Kind::Spawner
                    && changed("SpawnData")
                    && let Some(list) = new.data().and_then(|d| d.get("SpawnPotentials"))
                    && live.data().is_none_or(|d| !d.contains("SpawnPotentials"))
                {
                    live.data_mut().insert("SpawnPotentials", list.clone());
                }
                live.cargo.saved.take(&old.cargo.saved, &new.cargo.saved);
                if changed("Items") || changed("LootTable") {
                    live.cargo.replace(new.cargo.items);
                }
                live.sync.impulse = true;
                live.sync.dirty = true;
            }
            (StoredEntity::Boat(old), StoredEntity::Boat(new)) => {
                let live = self.boat_mut(slot);
                take!(live, old, new; pos, velocity, rotation, fall, on_ground);
                live.cargo.saved.take(&old.cargo.saved, &new.cargo.saved);
                if changed("Items") || changed("LootTable") {
                    live.cargo.replace(new.cargo.items);
                }
                live.sync.impulse = true;
            }
            (StoredEntity::Fireball(old), StoredEntity::Fireball(new)) => {
                let live = self.fireball_mut(slot);
                // A player's pearl holds chunks and is saved and discarded
                // through its owner, so an edit can't take it away.
                if !live.player_pearl {
                    take!(live, old, new; owner);
                }
                take!(live, old, new; portal_cooldown, pos, velocity, rotation,
                    left_owner, has_been_shot, no_gravity, on_ground, fall);
                // The viewer's movement base and the next send are not saved fields.
                if let (Payload::Guided(current), Payload::Guided(before), Payload::Guided(after)) =
                    (&mut live.payload, &old.payload, &new.payload)
                {
                    take!(current, before, after; target, direction, remaining, course);
                } else if old.payload != new.payload || live.holds_item() {
                    live.payload = new.payload;
                }
                merge(&mut live.extra, &old.extra, &new.extra);
            }
            (StoredEntity::Cloud(old), StoredEntity::Cloud(new)) => {
                let live = self.cloud_mut(slot);
                live.turned |= old.rotation != new.rotation;
                take!(live, old, new; owner, pos, rotation, age, wait, duration, delay, duration_on_use,
                    radius, shrink, radius_on_use, on_ground, breath);
                if changed("potion_contents") || changed("potion_duration_scale") {
                    live.contents = new.contents;
                }
                live.saved.take(&old.saved, &new.saved);
            }
            (StoredEntity::Crystal(old), StoredEntity::Crystal(new)) => {
                let live = self.crystal_mut(slot);
                take!(live, old, new; pos, velocity, rotation, on_ground, beam, base);
                live.saved.take(&old.saved, &new.saved);
            }
            (StoredEntity::Painting(old), StoredEntity::Painting(new)) => {
                let live = self.painting_mut(slot);
                take!(live, old, new; anchor, face, velocity, on_ground);
                // Reading the wall facing realigns even a previously rotated painting.
                live.rotation = new.rotation;
                if changed("variant") {
                    live.variant = new.variant;
                }
                live.saved.take(&old.saved, &new.saved);
            }
            (StoredEntity::Cushion(old), StoredEntity::Cushion(new)) => {
                let live = self.cushion_mut(slot);
                take!(live, old, new; pos, block, rotation, velocity, colour, on_ground);
                live.saved.take(&old.saved, &new.saved);
            }
            (StoredEntity::Frame(old), StoredEntity::Frame(new)) => {
                let live = self.frame_mut(slot);
                take!(live, old, new; anchor, face, turn, chance, fixed, invisible, velocity, on_ground);
                live.rotation = new.rotation;
                if changed("Item") {
                    live.item = new.item;
                }
                live.saved.take(&old.saved, &new.saved);
            }
            (StoredEntity::Eye(old), StoredEntity::Eye(new)) => {
                let live = self.eye_mut(slot);
                take!(live, old, new; pos, velocity, rotation);
                if changed("Item") {
                    live.stack = new.stack;
                }
                live.saved.take(&old.saved, &new.saved);
            }
            (StoredEntity::OminousItem(old), StoredEntity::OminousItem(new)) => {
                let live = self.ominous_item_mut(slot);
                if old.pos != new.pos || old.rotation != new.rotation {
                    live.sync.changing(live.now());
                }
                take!(live, old, new; pos, rotation, delay, on_ground);
                if changed("item") {
                    live.stack = new.stack;
                }
                live.saved.take(&old.saved, &new.saved);
            }
            (StoredEntity::Fangs(old), StoredEntity::Fangs(new)) => {
                let live = self.fangs_mut(slot);
                if old.pos != new.pos || old.yaw != new.yaw || old.sync.pitch != new.sync.pitch {
                    live.sync.changing(live.now());
                    live.sync.pitch = new.sync.pitch;
                }
                take!(live, old, new; pos, yaw, owner, warmup, on_ground);
                live.saved.take(&old.saved, &new.saved);
            }
            (StoredEntity::Stand(old), StoredEntity::Stand(new)) => {
                self.stand_mut(slot)
                    .become_edited(&old, new, changed("equipment"));
            }
            (StoredEntity::Prop(_), StoredEntity::Prop(mut new)) => {
                // What a text says is worked out by the game, not read back.
                let live = self.prop_mut(slot);
                let kept = live.kept("text").cloned();
                if let (Some(old), Some(new)) = (live.words_mut(), new.words_mut()) {
                    new.text = old.text.clone();
                }
                if let Some(raw) = kept {
                    new.keep("text", raw);
                }
                live.become_edited(new);
            }
            (StoredEntity::Mob(old), StoredEntity::Mob(new)) => {
                adopt_mob(self.mob_mut(slot), old, new, changed("attributes"), now);
            }
            // Both came from one type, so they are of one kind.
            _ => {}
        }
    }
}

fn adopt_mob(live: &mut Mob, mut old: Mob, mut new: Mob, attributes: bool, now: i64) {
    for mob in [&mut old, &mut new] {
        super::mob::vanilla::mounts::start_pose(mob, now);
    }
    let effects = |mob: &Mob| {
        let mut nbt = Compound::new();
        mob.effects.save(&mut nbt);
        nbt
    };
    if effects(&old) != effects(&new) {
        live.effects.edit_saved(std::mem::take(&mut new.effects));
        live.sync.mark_effects_changed();
    }
    // Look at everything its type saves before the parts are moved out.
    let fields = |mob: &Mob| {
        let hooks = &mob.ty.hooks;
        let mut nbt = Compound::new();
        for write in [hooks.write_fields, hooks.write_memories]
            .into_iter()
            .flatten()
        {
            write(mob, &mut nbt);
        }
        nbt
    };
    if fields(&old) != fields(&new) || attributes {
        let mut data = new.data.take();
        if let Some(edited) = data.as_mut().and_then(villager)
            && let Some(live) = live.villager_mut()
        {
            // Whoever is trading with it goes on doing so.
            edited.customer = live.customer;
            edited.traded_with = live.traded_with;
            edited.answered = live.answered;
            edited.last_restock_day = live.last_restock_day;
            edited.brain = std::mem::take(&mut live.brain);
        }
        let was = std::mem::replace(&mut live.data, data);
        if let Some(edited) = live.ty.hooks.edited {
            edited(live, was);
        }
    }
    if old.pos != new.pos {
        live.reset_navigation();
    }
    take!(live, old, new; pos, vel, yaw, pitch, fall, health, hurt_ticks, death_ticks, air,
        on_ground, no_ai, fire, frozen_ticks, variant, voice, follow_bonus);
    if old.yaw != new.yaw {
        live.head_yaw = new.yaw;
    }
    live.flags.take(old.flags, new.flags);
    if old.age != new.age {
        live.set_age(new.age);
    }
    if old.goals.in_love() != new.goals.in_love() {
        live.goals.set_in_love(new.goals.in_love());
    }
    for (live, (old, new)) in live.state.iter_mut().zip(old.state.iter().zip(new.state)) {
        if *old != new {
            *live = new;
        }
    }
    let cooldown = [old.portal_cooldown(), new.portal_cooldown()];
    if live.ticks != 0 && old.gear() != new.gear() {
        live.effects.remember_gear(old.gear());
    }
    if live.effects.has_removed_gear() {
        for (slot, name, stack) in old.equipped() {
            if !crate::inventory::same_stack(&stack, &new.equipment(name)) {
                live.effects.edit_gear(usize::from(slot));
            }
        }
    }
    merge(&mut live.extra, &old.extra, &new.extra);
    if attributes {
        live.effects
            .set_body_scale(live.attribute("minecraft:scale", 1.) as f32);
    }
    live.dressed();
    live.wake();
    if cooldown[0] != cooldown[1] {
        live.set_portal_cooldown(cooldown[1]);
    }
    live.sync.mark_urgent();
}

fn villager(data: &mut Box<dyn super::mob::MobData>) -> Option<&mut Villager> {
    (&mut **data as &mut dyn std::any::Any).downcast_mut()
}

/// Takes what the edit changed of the data an entity keeps but doesn't use.
pub(super) fn merge(
    live: &mut Option<Arc<Compound>>,
    old: &Option<Arc<Compound>>,
    new: &Option<Arc<Compound>>,
) {
    if old == new {
        return;
    }
    let get = |from: &Option<Arc<Compound>>, key: &str| from.as_ref()?.get(key).cloned();
    let kept = Arc::make_mut(live.get_or_insert_default());
    for (key, value) in new.iter().flat_map(|nbt| nbt.iter()) {
        if get(old, key).as_ref() != Some(value) {
            kept.insert(key, value.clone());
        }
    }
    for (key, _) in old.iter().flat_map(|nbt| nbt.iter()) {
        if get(new, key).is_none() {
            kept.remove(key);
        }
    }
    if kept.is_empty() {
        *live = None;
    }
}

/// Finds what can be kept of an edit that can't be read back as a whole. A
/// key that spoils it counts as missing, or keeps its old value if it can't
/// be done without.
fn salvage(before: &Compound, edited: &Compound, mobs: &MobRegistry) -> Compound {
    let mut kept = before.clone();
    let reads = |nbt: &Compound| StoredEntity::read_edited(nbt, mobs).is_some();
    let keys = before.iter().chain(edited.iter()).map(|(key, _)| key);
    let mut seen = std::collections::HashSet::new();
    for key in keys.filter(|key| seen.insert(*key)) {
        let (old, new) = (before.get(key), edited.get(key));
        if old == new {
            continue;
        }
        if let Some(new) = new {
            kept.insert(key, new.clone());
            if reads(&kept) {
                continue;
            }
        }
        kept.remove(key);
        if let Some(old) = old
            && !reads(&kept)
        {
            kept.insert(key, old.clone());
        }
    }
    kept
}

/// Puts the fields every entity has into the shape a save gives them.
fn tidy(nbt: &mut Compound, before: &Compound) {
    // One bad number spoils the whole place, and it ends up at the origin.
    let numbers = |nbt: &Compound, key: &str, count: usize| -> Option<Vec<f64>> {
        let list: Option<Vec<f64>> = match nbt.get(key)? {
            Tag::List(list) => list.iter().take(count).map(Tag::as_double).collect(),
            Tag::ByteArray(list) => Some(list.iter().map(|&n| n.into()).collect()),
            Tag::IntArray(list) => Some(list.iter().map(|&n| n.into()).collect()),
            Tag::LongArray(list) => Some(list.iter().map(|&n| n as f64).collect()),
            _ => None,
        };
        list.filter(|list| list.len() >= count)
    };
    let doubles = |list: Vec<f64>| list.into_iter().map(Tag::Double).collect::<Vec<_>>();
    let was = |key: &str, count| numbers(before, key, count).unwrap_or_else(|| vec![0.0; count]);
    let finite = |n: f64| if n.is_finite() { n } else { 0.0 };
    let pos = numbers(nbt, "Pos", 3).unwrap_or_else(|| vec![0.0; 3]);
    let pos = pos.into_iter().zip(saved::FARTHEST);
    let pos = pos.map(|(n, limit)| n.clamp(-limit, limit)).collect();
    nbt.insert("Pos", doubles(pos));
    let motion = numbers(nbt, "Motion", 3).unwrap_or_else(|| vec![0.0; 3]);
    let motion = match motion.iter().any(|n| n.is_nan()) {
        true => was("Motion", 3),
        false => motion,
    };
    let slow = |n: f64| if n.abs() <= 10.0 { n } else { 0.0 };
    nbt.insert("Motion", doubles(motion.into_iter().map(slow).collect()));
    // A number that isn't real leaves an angle as it was.
    let mut rotation = numbers(nbt, "Rotation", 2).unwrap_or_else(|| vec![0.0; 2]);
    for (angle, was) in rotation.iter_mut().zip(was("Rotation", 2)) {
        if !(*angle as f32).is_finite() {
            *angle = was;
        }
    }
    let turned = (rotation[0] as f32) % 360.0;
    let tilted = ((rotation[1] as f32) % 360.0).clamp(-90.0, 90.0);
    nbt.insert("Rotation", vec![Tag::Float(turned), Tag::Float(tilted)]);

    let air = nbt.short("Air").unwrap_or(300);
    let fire = nbt.short("Fire").unwrap_or(0);
    let cooldown = nbt.int("PortalCooldown").unwrap_or(0);
    let frozen = nbt.int("TicksFrozen").unwrap_or(0);
    let fall = nbt.double("fall_distance").map_or(0.0, finite);
    nbt.insert("Air", air);
    nbt.insert("Fire", fire);
    nbt.insert("PortalCooldown", cooldown);
    nbt.insert("fall_distance", fall);
    if frozen > 0 {
        nbt.insert("TicksFrozen", frozen);
    } else {
        nbt.remove("TicksFrozen");
    }
    for key in ["OnGround", "Invulnerable"] {
        let on = nbt.bool(key) == Some(true);
        nbt.insert(key, on);
    }
    // These are only saved while they are set.
    for key in [
        "CustomNameVisible",
        "Silent",
        "NoGravity",
        "Glowing",
        "HasVisualFire",
    ] {
        if nbt.bool(key) == Some(true) {
            nbt.insert(key, true);
        } else {
            nbt.remove(key);
        }
    }
    if let Some(tags) = nbt.get("Tags") {
        let mut kept: Vec<Tag> = Vec::new();
        for tag in tags.as_list().unwrap_or_default().iter().take(1024) {
            if tag.as_str().is_none() {
                break;
            }
            if !kept.contains(tag) {
                kept.push(tag.clone());
            }
        }
        match kept.is_empty() {
            true => nbt.remove("Tags"),
            false => nbt.insert("Tags", kept),
        };
    }
    if nbt.get("equipment") != before.get("equipment") {
        let gear = nbt
            .compound("equipment")
            .into_iter()
            .flat_map(Compound::iter);
        let gear: Compound = gear
            .filter_map(|(slot, item)| Some((slot, whole(item)?)))
            .collect();
        match gear.is_empty() {
            true => nbt.remove("equipment"),
            false => nbt.insert("equipment", gear),
        };
    }
    if nbt.get("Inventory") != before.get("Inventory") {
        let items = nbt.list("Inventory").unwrap_or_default();
        let items: Vec<Tag> = items.iter().filter_map(whole).collect();
        nbt.insert("Inventory", items);
    }
    if nbt.contains("data") && nbt.compound("data").is_none_or(Compound::is_empty) {
        nbt.remove("data");
    }
}

/// An item as a save writes it, or nothing if it can't be made out.
fn whole(item: &Tag) -> Option<Tag> {
    let stack = ItemStack::from_nbt(item.as_compound()?).ok()?;
    stack.to_nbt(|_| {}).map(Tag::compound)
}
