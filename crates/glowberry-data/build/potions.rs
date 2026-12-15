//! Built-in potion facts checked by the mob probe. Neither the data generator
//! nor the jar's data files list the effects in the potion registry.
use std::fmt::Write;

use super::IdMaps;

pub fn generate(out: &mut String, ids: &IdMaps) {
    modifiers(out, ids);
    let potions = &ids["minecraft:potion"];
    let effects = &ids["minecraft:mob_effect"];
    let mut doses = vec![Vec::new(); potions.len()];
    let mut add = |potion: &str, effect: &str, ticks: u16, amplifier: u8| {
        let index = potions[&format!("minecraft:{potion}")] as usize;
        let id = u8::try_from(effects[&format!("minecraft:{effect}")]).unwrap();
        doses[index].push((id, ticks, amplifier));
    };

    for (potion, effect, normal, extended, strong, level) in [
        ("leaping", "jump_boost", 3600, 9600, 1800, 1),
        ("swiftness", "speed", 3600, 9600, 1800, 1),
        ("strength", "strength", 3600, 9600, 1800, 1),
        ("slowness", "slowness", 1800, 4800, 400, 3),
        ("poison", "poison", 900, 1800, 432, 1),
        ("regeneration", "regeneration", 900, 1800, 450, 1),
    ] {
        add(potion, effect, normal, 0);
        add(&format!("long_{potion}"), effect, extended, 0);
        add(&format!("strong_{potion}"), effect, strong, level);
    }
    for (name, normal, extended) in [
        ("weakness", 1800, 4800),
        ("slow_falling", 1800, 4800),
        ("freezing", 900, 1800),
        ("fire_resistance", 3600, 9600),
        ("night_vision", 3600, 9600),
        ("invisibility", 3600, 9600),
        ("water_breathing", 3600, 9600),
    ] {
        add(name, name, normal, 0);
        add(&format!("long_{name}"), name, extended, 0);
    }
    for (name, effect) in [("healing", "instant_health"), ("harming", "instant_damage")] {
        add(name, effect, 1, 0);
        add(&format!("strong_{name}"), effect, 1, 1);
    }
    for (name, ticks, slow, resist) in [
        ("turtle_master", 400, 3, 2),
        ("long_turtle_master", 800, 3, 2),
        ("strong_turtle_master", 400, 5, 3),
    ] {
        add(name, "slowness", ticks, slow);
        add(name, "resistance", ticks, resist);
    }
    add("luck", "luck", 6000, 0);
    for name in ["infested", "oozing", "weaving", "wind_charged"] {
        add(name, name, 3600, 0);
    }

    // A flat array with a sentinel offset keeps the table free of pointers.
    let mut offsets = vec![0_u16];
    let mut rows = Vec::new();
    for dose in doses {
        rows.extend(dose);
        offsets.push(rows.len().try_into().unwrap());
    }
    writeln!(out, "static POTION_OFFSETS: &[u16] = &{offsets:?};").unwrap();
    writeln!(out, "static POTION_EFFECTS: &[(u8, u16, u8)] = &{rows:?};").unwrap();
}

// The effect registry has no JSON definitions. The effects probe records
// these templates at level one, including the float to double conversions.
fn modifiers(out: &mut String, ids: &IdMaps) {
    let effects = &ids["minecraft:mob_effect"];
    let attributes = &ids["minecraft:attribute"];
    writeln!(out, "pub mod attribute {{").unwrap();
    for name in [
        "max_health",
        "max_absorption",
        "attack_damage",
        "luck",
        "attack_speed",
        "movement_speed",
        "jump_strength",
    ] {
        let id = attributes[&format!("minecraft:{name}")];
        writeln!(out, "pub const {}: u16 = {id};", name.to_ascii_uppercase()).unwrap();
    }
    writeln!(out, "}}").unwrap();
    writeln!(out, "pub static EFFECT_MODIFIERS: &[EffectModifier] = &[").unwrap();
    for (effect, attribute, suffix, amount, operation) in [
        ("speed", "movement_speed", "speed", 0.2_f32, 2),
        ("slowness", "movement_speed", "slowness", -0.15, 2),
        ("haste", "attack_speed", "haste", 0.1, 2),
        ("mining_fatigue", "attack_speed", "mining_fatigue", -0.1, 2),
        ("strength", "attack_damage", "strength", 3., 0),
        ("weakness", "attack_damage", "weakness", -4., 0),
        ("jump_boost", "safe_fall_distance", "jump_boost", 1., 0),
        (
            "invisibility",
            "waypoint_transmit_range",
            "waypoint_transmit_range_hide",
            -1.,
            2,
        ),
        ("health_boost", "max_health", "health_boost", 4., 0),
        ("absorption", "max_absorption", "absorption", 4., 0),
        ("luck", "luck", "luck", 1., 0),
        ("unluck", "luck", "unluck", -1., 0),
    ] {
        let effect = effects[&format!("minecraft:{effect}")];
        let attribute = attributes[&format!("minecraft:{attribute}")];
        writeln!(out, "EffectModifier {{ effect: {effect}, attribute: {attribute}, id: \"minecraft:effect.{suffix}\", amount: {amount:?}, operation: {operation} }},").unwrap();
    }
    writeln!(out, "];").unwrap();
}
