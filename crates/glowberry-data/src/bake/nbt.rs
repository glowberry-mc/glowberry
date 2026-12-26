//! JSON to network NBT, the way vanilla's NBT ops would encode it: booleans
//! as bytes, whole numbers as ints (longs if they don't fit), other numbers as
//! doubles unless the registry codec declares floats. Lists of mixed kinds get each element wrapped in a compound under
//! the key "", as vanilla does.

use serde_json::Value;

const BYTE: u8 = 1;
const INT: u8 = 3;
const LONG: u8 = 4;
const FLOAT: u8 = 5;
const DOUBLE: u8 = 6;
const STRING: u8 = 8;
const LIST: u8 = 9;
const COMPOUND: u8 = 10;
const INT_ARRAY: u8 = 11;

fn kind(value: &Value, real: u8) -> u8 {
    match value {
        Value::Bool(_) => BYTE,
        Value::Number(n) if n.is_i64() || n.is_u64() => match n.as_i64() {
            Some(v) if i32::try_from(v).is_ok() => INT,
            _ => LONG,
        },
        Value::Number(_) => real,
        Value::String(_) => STRING,
        Value::Array(items)
            if real == FLOAT
                && !items.is_empty()
                && items.iter().all(|item| kind(item, real) == INT) =>
        {
            INT_ARRAY
        }
        Value::Array(_) => LIST,
        Value::Object(_) | Value::Null => COMPOUND,
    }
}

pub fn write_root(value: &Value, out: &mut Vec<u8>) -> Option<()> {
    write(value, out, DOUBLE)
}

pub fn write_floats(value: &Value, out: &mut Vec<u8>) -> Option<()> {
    write(value, out, FLOAT)
}

fn write(value: &Value, out: &mut Vec<u8>, real: u8) -> Option<()> {
    out.push(kind(value, real));
    payload(value, out, real)
}

fn string(text: &str, out: &mut Vec<u8>) -> Option<()> {
    let start = out.len();
    out.extend_from_slice(&[0, 0]);
    let len = glowberry_nbt::mutf8::encode_into(text, out).ok()?;
    out[start..start + 2].copy_from_slice(&len.to_be_bytes());
    Some(())
}

fn payload(value: &Value, out: &mut Vec<u8>, real: u8) -> Option<()> {
    match value {
        Value::Bool(b) => out.push(u8::from(*b)),
        Value::Number(n) => match kind(value, real) {
            INT => out.extend_from_slice(&(n.as_i64().unwrap() as i32).to_be_bytes()),
            LONG => out.extend_from_slice(&n.as_i64()?.to_be_bytes()),
            _ => decimal(n.as_f64()?, real, out),
        },
        Value::String(s) => string(s, out)?,
        Value::Array(items) if kind(value, real) == INT_ARRAY => {
            out.extend_from_slice(&(items.len() as i32).to_be_bytes());
            for item in items {
                out.extend_from_slice(&(item.as_i64()? as i32).to_be_bytes());
            }
        }
        Value::Array(items) => {
            let mut kinds = items.iter().map(|item| kind(item, real));
            let first = kinds.next().unwrap_or(0);
            let mixed = kinds.any(|k| k != first);
            // Ints and doubles mixed together become doubles, like vanilla's lists of numbers.
            let numeric = items.iter().all(|v| v.is_number());
            if mixed && numeric {
                out.push(real);
                out.extend_from_slice(&(items.len() as i32).to_be_bytes());
                for item in items {
                    decimal(item.as_f64()?, real, out);
                }
                return Some(());
            }
            out.push(if mixed { COMPOUND } else { first });
            out.extend_from_slice(&(items.len() as i32).to_be_bytes());
            for item in items {
                if mixed && !item.is_object() {
                    out.push(kind(item, real));
                    string("", out)?;
                    payload(item, out, real)?;
                    out.push(0);
                } else {
                    payload(item, out, real)?;
                }
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                // Impulse vectors use double coordinates.
                let real = if matches!(
                    key.as_str(),
                    "coordinate_scale" | "direction" | "minecraft:movement"
                ) {
                    DOUBLE
                } else {
                    real
                };
                out.push(kind(item, real));
                string(key, out)?;
                payload(item, out, real)?;
            }
            out.push(0);
        }
        Value::Null => out.push(0),
    }
    Some(())
}

fn decimal(number: f64, real: u8, out: &mut Vec<u8>) {
    if real == FLOAT {
        out.extend_from_slice(&(number as f32).to_be_bytes());
    } else {
        out.extend_from_slice(&number.to_be_bytes());
    }
}
