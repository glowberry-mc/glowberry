//! Reading worldgen definitions from data pack JSON.

use serde_json::Value;

use crate::noise::NoiseParams;

/// Parsed terrain definitions shared across dimensions and seeds. The
/// generators own their compiled rules, so this can be dropped afterwards.
pub struct Worldgen(pub(crate) Value);

impl Worldgen {
    /// Parses the open terrain image once for a batch of generators.
    pub fn load() -> Self {
        Self(
            serde_json::from_str(crate::bake::worldgen_json())
                .expect("the terrain image's worldgen data"),
        )
    }
}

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
