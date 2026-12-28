//! Attributes a command or a save has changed. They stay in the `attributes`
//! list of the entity's NBT, so one that nobody touched holds nothing.
//! Bases and bounds are from the entity command probe's `attributes`,
//! `attribute_bases` and `attribute_ranges` recordings.

use std::borrow::Cow;

use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::play::AttributeModifier;

const LIST: &str = "attributes";
pub const OPERATIONS: [&str; 3] = ["add_value", "add_multiplied_base", "add_multiplied_total"];

/// What a player starts with, if they have the attribute at all, and the
/// range its value is held to. The base itself is kept as it was given.
#[rustfmt::skip]
const ATTRIBUTES: [(&str, Option<f64>, f64, f64); 40] = [
    ("minecraft:air_drag_modifier", Some(1.), 0., 2048.),
    ("minecraft:armor", Some(0.), 0., 30.),
    ("minecraft:armor_toughness", Some(0.), 0., 20.),
    ("minecraft:attack_damage", Some(1.), 0., 2048.),
    ("minecraft:attack_knockback", Some(0.), 0., 5.),
    ("minecraft:attack_speed", Some(4.), 0., 1024.),
    ("minecraft:below_name_distance", Some(10.), 0., 512.),
    ("minecraft:block_break_speed", Some(1.), 0., 1024.),
    ("minecraft:block_interaction_range", Some(4.5), 0., 64.),
    ("minecraft:bounciness", Some(0.), 0., 1.),
    ("minecraft:burning_time", Some(1.), 0., 1024.),
    ("minecraft:camera_distance", Some(4.), 0., 32.),
    ("minecraft:entity_interaction_range", Some(3.), 0., 64.),
    ("minecraft:explosion_knockback_resistance", Some(0.), 0., 1.),
    ("minecraft:fall_damage_multiplier", Some(1.), 0., 100.),
    ("minecraft:flying_speed", None, 0., 1024.),
    ("minecraft:follow_range", None, 0., 2048.),
    ("minecraft:friction_modifier", Some(1.), 0., 2048.),
    ("minecraft:gravity", Some(0.08), -1., 1.),
    ("minecraft:jump_strength", Some(0.42_f32 as f64), 0., 32.),
    ("minecraft:knockback_resistance", Some(0.), -2., 1.),
    ("minecraft:luck", Some(0.), -1024., 1024.),
    ("minecraft:max_absorption", Some(0.), 0., 2048.),
    ("minecraft:max_health", Some(20.), 1., 1024.),
    ("minecraft:mining_efficiency", Some(0.), 0., 1024.),
    ("minecraft:movement_efficiency", Some(0.), 0., 1.),
    ("minecraft:movement_speed", Some(0.1_f32 as f64), 0., 1024.),
    ("minecraft:name_tag_distance", Some(64.), 0., 512.),
    ("minecraft:oxygen_bonus", Some(0.), 0., 1024.),
    ("minecraft:safe_fall_distance", Some(3.), -1024., 1024.),
    ("minecraft:scale", Some(1.), 0.0625, 16.),
    ("minecraft:sneaking_speed", Some(0.3), 0., 1.),
    ("minecraft:spawn_reinforcements", None, 0., 1.),
    ("minecraft:step_height", Some(0.6), 0., 10.),
    ("minecraft:submerged_mining_speed", Some(0.2), 0., 20.),
    ("minecraft:sweeping_damage_ratio", Some(0.), 0., 1.),
    ("minecraft:tempt_range", None, 0., 2048.),
    ("minecraft:water_movement_efficiency", Some(0.), 0., 1.),
    ("minecraft:waypoint_receive_range", Some(60_000_000.), 0., 60_000_000.),
    ("minecraft:waypoint_transmit_range", Some(60_000_000.), 0., 60_000_000.),
];

/// What a player has before anything changes it.
pub fn player_base(name: &str) -> Option<f64> {
    ATTRIBUTES.iter().find(|row| row.0 == name)?.1
}

/// The value modifiers bring a base to, held to its range. `modifiers` lists
/// them afresh for each sort, which vanilla applies in turn.
pub fn value<'a, I>(name: &str, base: f64, modifiers: impl Fn() -> I) -> f64
where
    I: IntoIterator<Item = AttributeModifier<'a>>,
{
    let of = |operation| {
        modifiers()
            .into_iter()
            .filter(move |modifier| modifier.operation == operation)
            .map(|modifier| modifier.amount)
    };
    let sum = of(0).fold(base, |sum, amount| sum + amount);
    let scaled = of(1).fold(sum, |total, amount| total + sum * amount);
    let value = of(2).fold(scaled, |total, amount| total * (1. + amount));
    let Some(&(_, _, low, high)) = ATTRIBUTES.iter().find(|row| row.0 == name) else {
        return value;
    };
    // Endless modifiers can cancel out into NaN.
    if value.is_nan() {
        low
    } else {
        value.clamp(low, high)
    }
}

/// The base in a saved entry. NaN isn't one.
pub fn base(entry: &Compound) -> Option<f64> {
    entry.double("base").filter(|base| !base.is_nan())
}

/// The saved entry for an attribute, if anything has changed it.
pub fn entry<'a>(nbt: Option<&'a Compound>, name: &str) -> Option<&'a Compound> {
    nbt?.list(LIST)?
        .iter()
        .filter_map(Tag::as_compound)
        .find(|entry| entry.str("id") == Some(name))
}

/// The list with every id in full, as commands often leave out the namespace.
pub fn in_full(list: &Tag) -> Cow<'_, Tag> {
    let short = |entry: &Compound| {
        let id = entry.str("id").filter(|id| !id.contains(':'))?;
        Some(format!("minecraft:{id}"))
    };
    let mut list = Cow::Borrowed(list);
    let entries = list.as_list().unwrap_or_default();
    if entries
        .iter()
        .filter_map(Tag::as_compound)
        .any(|entry| short(entry).is_some())
        && let Tag::List(entries) = list.to_mut()
    {
        for entry in entries.iter_mut().filter_map(Tag::as_compound_mut) {
            if let Some(id) = short(entry) {
                entry.insert("id", id);
            }
        }
    }
    list
}

pub fn modifiers(entry: Option<&Compound>) -> impl Iterator<Item = AttributeModifier<'_>> {
    entry
        .and_then(|entry| entry.list("modifiers"))
        .into_iter()
        .flatten()
        .filter_map(|tag| {
            let modifier = tag.as_compound()?;
            let operation = modifier.str("operation")?;
            Some(AttributeModifier {
                id: modifier.str("id")?,
                amount: modifier.double("amount")?,
                operation: OPERATIONS.iter().position(|&name| name == operation)? as i32,
            })
        })
}

/// What a command does to one attribute.
#[derive(Clone, Copy)]
pub enum Change<'a> {
    Base(f64),
    Add(AttributeModifier<'a>),
    Remove(&'a str),
}

/// Player defaults and scaled mob attributes are already listed on save.
pub fn change_implicit(nbt: &mut Compound, name: &str, base: f64, change: Change<'_>) {
    edit(nbt, name, base, change, false);
}

/// A mob or stand keeps an attribute a command touched, even at its default.
pub fn change(nbt: &mut Compound, name: &str, base: f64, change: Change<'_>) {
    // A changing base (for example a chasing ravager) can be written in
    // place without copying the list and its modifiers every turn.
    if let Change::Base(value) = change
        && let Some(Tag::List(entries)) = nbt.get_mut(LIST)
        && let Some(base) = entries
            .iter_mut()
            .filter_map(Tag::as_compound_mut)
            .find(|entry| entry.str("id") == Some(name))
            .and_then(|entry| entry.get_mut("base"))
    {
        *base = Tag::Double(value);
        return;
    }
    edit(nbt, name, base, change, true);
}

fn edit(nbt: &mut Compound, name: &str, base: f64, change: Change<'_>, keep_default: bool) {
    let mut list = nbt.list(LIST).map(<[Tag]>::to_vec).unwrap_or_default();
    let at = list
        .iter()
        .position(|tag| tag.as_compound().and_then(|entry| entry.str("id")) == Some(name));
    let mut entry = match at {
        Some(at) => list[at].as_compound().cloned().unwrap_or_default(),
        None => Compound::new().with("id", name).with("base", base),
    };
    let mut kept: Vec<Tag> = entry
        .list("modifiers")
        .map(<[Tag]>::to_vec)
        .unwrap_or_default();
    match change {
        Change::Base(base) => {
            entry.insert("base", base);
        }
        Change::Add(modifier) => kept.push(Tag::compound(
            Compound::new()
                .with("id", modifier.id)
                .with("amount", modifier.amount)
                .with("operation", OPERATIONS[modifier.operation as usize]),
        )),
        Change::Remove(id) => {
            kept.retain(|tag| tag.as_compound().and_then(|entry| entry.str("id")) != Some(id));
        }
    }
    let usual = !keep_default && kept.is_empty() && entry.double("base") == Some(base);
    if kept.is_empty() {
        entry.remove("modifiers");
    } else {
        entry.insert("modifiers", kept);
    }
    match (at, usual) {
        (Some(at), true) => drop(list.remove(at)),
        (Some(at), false) => list[at] = Tag::compound(entry),
        (None, true) => {}
        (None, false) => list.push(Tag::compound(entry)),
    }
    if list.is_empty() {
        nbt.remove(LIST);
    } else {
        nbt.insert(LIST, list);
    }
}

/// What `/data` makes of the list. As in vanilla an edit only adds to it:
/// bases and modifiers it names are set and the rest stay. One modifier that
/// can't be read spoils the lot.
pub fn merged(before: &Compound, edited: &Compound, has: impl Fn(&str) -> bool) -> Vec<Tag> {
    let before = before.list(LIST).unwrap_or_default();
    let read = || -> Option<Vec<Tag>> {
        let mut list = before.to_vec();
        for entry in edited.list(LIST)?.iter().map(Tag::as_compound) {
            let name = qualified(entry?.str("id")?);
            let base = base(entry?);
            let known = list.iter().position(|tag| {
                let id = tag.as_compound().and_then(|entry| entry.str("id"));
                id == Some(&*name)
            });
            let mut kept: Vec<Tag> = known
                .and_then(|at| list[at].as_compound()?.list("modifiers"))
                .map(<[Tag]>::to_vec)
                .unwrap_or_default();
            for tag in entry?.list("modifiers").unwrap_or_default() {
                let modifier = tag.as_compound()?;
                let id = qualified(modifier.str("id")?);
                let operation = modifier.str("operation")?;
                let amount = modifier.double("amount")?;
                if !OPERATIONS.contains(&operation) {
                    return None;
                }
                kept.retain(|tag| {
                    tag.as_compound().and_then(|entry| entry.str("id")) != Some(&*id)
                });
                kept.push(Tag::compound(
                    Compound::new()
                        .with("id", &*id)
                        .with("amount", amount)
                        .with("operation", operation),
                ));
            }
            if !has(&name) {
                continue;
            }
            let mut entry = Compound::new()
                .with("id", &*name)
                .with("base", base.unwrap_or_default());
            if !kept.is_empty() {
                entry.insert("modifiers", kept);
            }
            match known {
                Some(at) => list[at] = Tag::compound(entry),
                None => list.push(Tag::compound(entry)),
            }
        }
        Some(list)
    };
    read().unwrap_or_else(|| before.to_vec())
}

fn qualified(id: &str) -> std::borrow::Cow<'_, str> {
    if id.contains(':') {
        id.into()
    } else {
        format!("minecraft:{id}").into()
    }
}

fn edit_entries(nbt: &mut Compound, edit: impl Fn(&mut Compound)) {
    let list = nbt.list(LIST).unwrap_or_default();
    let list: Vec<Tag> = list
        .iter()
        .filter_map(|tag| {
            let mut entry = tag.as_compound()?.clone();
            edit(&mut entry);
            let usual = player_base(entry.str("id")?);
            let changed = entry.contains("modifiers") || entry.double("base") != usual;
            changed.then(|| Tag::compound(entry))
        })
        .collect();
    if list.is_empty() {
        nbt.remove(LIST);
    } else {
        nbt.insert(LIST, list);
    }
}

/// Puts one of a player's bases back to what they all have.
pub fn forget_base(nbt: &mut Compound, name: &str) {
    edit_entries(nbt, |entry| {
        if entry.str("id") == Some(name)
            && let Some(base) = player_base(name)
        {
            entry.insert("base", base);
        }
    });
}

pub fn drop_modifiers(nbt: &mut Compound) {
    edit_entries(nbt, |entry| drop(entry.remove("modifiers")));
}

/// The entries of a saved player's list that differ from what every player
/// has. Vanilla writes them all, with the modifiers its effects brought.
pub fn unusual(nbt: &Compound) -> Option<Box<Compound>> {
    let mut list = Vec::new();
    for entry in nbt.list(LIST)?.iter().filter_map(Tag::as_compound) {
        let Some(name) = entry.str("id") else {
            continue;
        };
        let lasting: Vec<Tag> = entry
            .list("modifiers")
            .unwrap_or_default()
            .iter()
            .filter(|tag| {
                let id = tag.as_compound().and_then(|modifier| modifier.str("id"));
                !glowberry_data::EFFECT_MODIFIERS
                    .iter()
                    .any(|row| Some(row.id) == id)
            })
            .cloned()
            .collect();
        if lasting.is_empty() && entry.double("base") == player_base(name) {
            continue;
        }
        let mut entry = entry.clone();
        if lasting.is_empty() {
            entry.remove("modifiers");
        } else {
            entry.insert("modifiers", lasting);
        }
        list.push(Tag::compound(entry));
    }
    (!list.is_empty()).then(|| Box::new(Compound::new().with(LIST, list)))
}
