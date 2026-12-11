use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    fs,
    path::Path,
};

use serde_json::Value;

use crate::{block_data::registry_entries, const_name};

struct Key<'a> {
    id: u8,
    name: &'a str,
    ty: String,
    values: Vec<&'a str>,
}

pub fn generate(out_dir: &Path, report: &Value, registries: &Value) {
    let mut blocks: Vec<_> = registry_entries(registries, "minecraft:block")
        .iter()
        .collect();
    blocks.sort_unstable_by_key(|(_, value)| value["protocol_id"].as_u64().unwrap());

    let mut keys = BTreeMap::<String, Key<'_>>::new();
    let mut out = String::from("static STATE_PROPERTIES: &[StateProperty] = &[\n");
    let mut rows = 0u16;
    let mut offsets = Vec::new();
    let mut value_codes = Vec::new();
    let mut domains = HashMap::<Vec<u8>, u16>::new();

    // Collect key values before emitting rows, so a direction keeps its code
    // across properties whose allowed directions or value order differ.
    let mut planned = Vec::new();
    for (block, _) in blocks {
        let mut digits = Vec::new();
        let properties = report[block]["properties"].as_object();
        for (name, values) in properties.into_iter().flatten() {
            let values: Vec<_> = values
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            let (constant, ty) = property_kind(name, &values);
            let next_id = u8::try_from(keys.len()).unwrap();
            let key = keys.entry(constant.clone()).or_insert_with(|| Key {
                id: next_id,
                name,
                values: Vec::new(),
                ty: ty.clone(),
            });
            assert_eq!(key.name, name);
            assert_eq!(key.ty, ty);
            for &value in &values {
                if !key.values.contains(&value) {
                    key.values.push(value);
                }
            }
            digits.push((constant, values));
        }
        // serde_json's map ordering can depend on feature unification.
        digits.sort_unstable_by(|(left, _), (right, _)| keys[left].name.cmp(keys[right].name));
        planned.push((block, digits));
    }

    // Keys such as EAST and WEST use the same enum and therefore the same
    // codes, even if their allowed values differ in a future block.
    let mut enum_values = BTreeMap::<&str, Vec<&str>>::new();
    let mut max_number = 0u8;
    for key in keys.values() {
        match key.ty.as_str() {
            "bool" => {}
            "u8" => {
                for value in &key.values {
                    max_number = max_number.max(value.parse().unwrap());
                }
            }
            ty => {
                let variants = enum_values.entry(ty).or_default();
                for &value in &key.values {
                    if !variants.contains(&value) {
                        variants.push(value);
                    }
                }
            }
        }
    }
    let numbers: Vec<_> = (0..=max_number).map(|v| v.to_string()).collect();
    let number_names: Vec<_> = numbers.iter().map(String::as_str).collect();
    let values_for = |key: &Key<'_>| -> &[&str] {
        match key.ty.as_str() {
            "bool" => &["false", "true"],
            "u8" => &number_names,
            ty => &enum_values[ty],
        }
    };

    for (block, digits) in planned {
        offsets.push(rows);
        assert!(
            digits.len() <= u32::BITS as usize,
            "{block} has too many properties for the parser"
        );
        let mut radix = 1u16;
        let mut entries = Vec::new();
        // Work from the last property (the fastest digit), then emit by name.
        for (constant, values) in digits.into_iter().rev() {
            let key = &keys[&constant];
            let names = values_for(key);
            let codes: Vec<_> = values
                .iter()
                .map(|value| {
                    u8::try_from(names.iter().position(|name| name == value).unwrap()).unwrap()
                })
                .collect();
            let len = u8::try_from(values.len()).unwrap();
            let start = *domains.entry(codes.clone()).or_insert_with(|| {
                let start = u16::try_from(value_codes.len()).unwrap();
                value_codes.extend(codes);
                start
            });
            let stride = radix;
            radix = radix.checked_mul(u16::from(len)).unwrap();
            entries.push((key, stride, start, len, values));
        }

        let states = report[block]["states"].as_array().unwrap();
        assert_eq!(states.len(), usize::from(radix), "{block}");
        for (offset, state) in states.iter().enumerate() {
            for (key, stride, _, len, values) in &entries {
                let digit = offset / usize::from(*stride) % usize::from(*len);
                assert_eq!(
                    state["properties"][key.name], values[digit],
                    "{block} state {offset}"
                );
            }
        }

        for (key, stride, start, len, _) in entries.into_iter().rev() {
            writeln!(
                out,
                "StateProperty {{ stride: {stride}, start: {start}, len: {len}, key: {} }},",
                key.id
            )
            .unwrap();
            rows += 1;
        }
    }
    offsets.push(rows);
    writeln!(out, "];\nstatic PROPERTY_OFFSETS: &[u16] = &{offsets:?};").unwrap();
    writeln!(out, "static VALUE_CODES: &[u8] = &{value_codes:?};").unwrap();
    let mut sorted: Vec<_> = keys.values().collect();
    sorted.sort_unstable_by_key(|key| key.id);
    let names: Vec<_> = sorted.iter().map(|key| key.name).collect();
    writeln!(out, "static PROPERTY_NAMES: &[&str] = &{names:?};").unwrap();
    out.push_str("static PROPERTY_VALUES: &[&[&str]] = &[\n");
    for key in sorted {
        writeln!(out, "&{:?},", values_for(key)).unwrap();
    }

    out.push_str("];\n/// Typed property keys and their value enums.\npub mod property {\nuse super::{Property, PropertyValue};\n");
    for (constant, key) in &keys {
        writeln!(
            out,
            "pub const {constant}: Property<{}> = Property::new({});",
            key.ty, key.id
        )
        .unwrap();
    }
    for (ty, values) in enum_values {
        out.push_str("#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]\n#[repr(u8)]\n");
        writeln!(out, "pub enum {ty} {{").unwrap();
        for value in &values {
            writeln!(out, "{},", pascal_case(value)).unwrap();
        }
        writeln!(out, "}}\nimpl PropertyValue for {ty} {{\nfn from_code(code: u8) -> Self {{\nconst VALUES: &[{ty}] = &[").unwrap();
        for value in values {
            writeln!(out, "{ty}::{},", pascal_case(value)).unwrap();
        }
        out.push_str("];\nVALUES[usize::from(code)]\n}\nfn code(self) -> u8 { self as u8 }\n}\n");
    }
    out.push_str("}\n");
    fs::write(out_dir.join("properties.rs"), out).unwrap();
}

/// Vanilla reuses some serialised names for unrelated value types.
fn property_kind(name: &str, values: &[&str]) -> (String, String) {
    let has = |value| values.contains(&value);
    let (prefix, ty) = match name {
        "east" | "north" | "south" | "west" if has("up") => ("", "WireLink"),
        "east" | "north" | "south" | "west" if has("low") => ("WALL_", "WallHeight"),
        "east" | "north" | "south" | "west" => ("FENCE_", "bool"),
        "half" if has("upper") => ("DOUBLE_BLOCK_", "TallHalf"),
        "half" => ("", "BlockHalf"),
        "instrument" => ("", "NoteSound"),
        "orientation" => ("", "FaceAlignment"),
        "creaking_heart_state" => ("", "HeartActivity"),
        "potent_sulfur_state" => ("", "SulfurVentPhase"),
        "sculk_sensor_phase" => ("", "SculkListeningPhase"),
        "tilt" => ("", "DripleafTilt"),
        "trial_spawner_state" => ("", "TrialPhase"),
        "vault_state" => ("", "VaultPhase"),
        "facing" => ("", "Direction"),
        "shape" if has("straight") => ("", "StairCorner"),
        "shape" => ("RAIL_", "TrackShape"),
        "mode" if has("save") => ("STRUCTURE_", "StructureAction"),
        "mode" if has("compare") => ("COMPARATOR_", "Comparison"),
        "mode" => ("TEST_BLOCK_", "TestBlockAction"),
        "type" if has("single") => ("CHEST_", "ChestHalf"),
        "type" if has("sticky") => ("PISTON_", "PistonKind"),
        "type" => ("SLAB_", "SlabLayer"),
        _ if has("true") && has("false") && values.len() == 2 => ("", "bool"),
        _ if values.iter().all(|v| v.parse::<u8>().is_ok()) => ("", "u8"),
        _ => return (const_name(name), pascal_case(name)),
    };
    (format!("{prefix}{}", const_name(name)), ty.to_owned())
}

fn pascal_case(value: &str) -> String {
    value
        .split('_')
        .map(|part| {
            let (first, rest) = part.split_at(1);
            format!("{}{rest}", first.to_ascii_uppercase())
        })
        .collect()
}
