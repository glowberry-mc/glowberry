//! Reading worldgen definitions from data pack JSON.

use serde_json::Value;

use crate::noise::NoiseParams;

/// A noise definition, as `worldgen/noise/*.json` writes it.
pub fn noise_params(json: &Value) -> Result<NoiseParams, String> {
    let base_amplitude = json["base_amplitude"]
        .as_f64()
        .ok_or("noise without base_amplitude")?;
    let base_octave = json["base_octave"]
        .as_i64()
        .ok_or("noise without base_octave")? as i32;
    let count = json.get("octave_count").map_or(Some(1), Value::as_u64);
    let count = count.ok_or("bad octave_count")? as usize;
    let amplitude_modifiers = match json.get("amplitude_modifiers") {
        Some(list) => list
            .as_array()
            .ok_or("bad amplitude_modifiers")?
            .iter()
            .map(|v| v.as_f64().ok_or("bad amplitude modifier"))
            .collect::<Result<Vec<_>, _>>()?,
        None => vec![1.0; count],
    };
    if amplitude_modifiers.len() != count {
        return Err("amplitude_modifiers doesn't match octave_count".into());
    }
    Ok(NoiseParams {
        base_amplitude,
        base_octave,
        amplitude_modifiers,
    })
}

/// The worldgen definitions the build script gathered, as one JSON object.
pub const WORLDGEN_JSON: &str = include_str!(concat!(env!("OUT_DIR"), "/worldgen.json"));
