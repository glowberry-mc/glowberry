//! JSON to network NBT, the way vanilla's NBT ops would encode it: booleans
//! as bytes, whole numbers as ints (longs if they don't fit), other numbers as
//! doubles. Client codecs read any numeric tag, so the exact width doesn't
//! matter. Lists of mixed kinds get each element wrapped in a compound under
//! the key "", as vanilla does.

use serde_json::Value;

const BYTE: u8 = 1;
const INT: u8 = 3;
const LONG: u8 = 4;
const DOUBLE: u8 = 6;
const STRING: u8 = 8;
const LIST: u8 = 9;
const COMPOUND: u8 = 10;

fn kind(value: &Value) -> u8 {
    match value {
        Value::Bool(_) => BYTE,
        Value::Number(n) if n.is_i64() || n.is_u64() => match n.as_i64() {
            Some(v) if i32::try_from(v).is_ok() => INT,
            _ => LONG,
        },
        Value::Number(_) => DOUBLE,
        Value::String(_) => STRING,
        Value::Array(_) => LIST,
        Value::Object(_) | Value::Null => COMPOUND,
    }
}

pub fn write_root(value: &Value, out: &mut Vec<u8>) -> Option<()> {
    out.push(kind(value));
    payload(value, out)
}

fn string(text: &str, out: &mut Vec<u8>) -> Option<()> {
    // Only encode strings for which modified UTF-8 agrees with UTF-8.
    if text.as_bytes().iter().any(|&b| b == 0 || b >= 0xf0) {
        return None;
    }
    out.extend_from_slice(&u16::try_from(text.len()).ok()?.to_be_bytes());
    out.extend_from_slice(text.as_bytes());
    Some(())
}

fn payload(value: &Value, out: &mut Vec<u8>) -> Option<()> {
    match value {
        Value::Bool(b) => out.push(u8::from(*b)),
        Value::Number(n) => match kind(value) {
            INT => out.extend_from_slice(&(n.as_i64().unwrap() as i32).to_be_bytes()),
            LONG => out.extend_from_slice(&n.as_i64()?.to_be_bytes()),
            _ => out.extend_from_slice(&n.as_f64().unwrap().to_be_bytes()),
        },
        Value::String(s) => string(s, out)?,
        Value::Array(items) => {
            let mut kinds = items.iter().map(kind);
            let first = kinds.next().unwrap_or(0);
            let mixed = kinds.any(|k| k != first);
            // Ints and doubles mixed together become doubles, like vanilla's lists of numbers.
            let numeric = items.iter().all(|v| v.is_number());
            if mixed && numeric {
                out.push(DOUBLE);
                out.extend_from_slice(&(items.len() as i32).to_be_bytes());
                for item in items {
                    out.extend_from_slice(&item.as_f64().unwrap().to_be_bytes());
                }
                return Some(());
            }
            out.push(if mixed { COMPOUND } else { first });
            out.extend_from_slice(&(items.len() as i32).to_be_bytes());
            for item in items {
                if mixed && !item.is_object() {
                    out.push(kind(item));
                    string("", out)?;
                    payload(item, out)?;
                    out.push(0);
                } else {
                    payload(item, out)?;
                }
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                out.push(kind(item));
                string(key, out)?;
                payload(item, out)?;
            }
            out.push(0);
        }
        Value::Null => out.push(0),
    }
    Some(())
}
