//! Minecraft's sine and cosine: the angle is quantised to one of 65,536
//! steps a turn and the result rounded to single precision. Carvers steer by
//! them, so their exact values decide where tunnels go.

const STEPS_PER_RADIAN: f64 = 10430.378350470453;

include!(concat!(env!("OUT_DIR"), "/sine_table.rs"));

#[inline]
fn step_sine(step: i64) -> f32 {
    let s = (step & 0xFFFF) as usize;
    // At half a turn, `f64::sin(PI)` is `+1.2246468e-16` rather than `-0.0`.
    if s == 32_768 {
        return f32::from_bits(0x250d_3132);
    }
    let idx = s & 0x3FFF;
    match s >> 14 {
        0 => QUARTER_SINE[idx],
        1 => QUARTER_SINE[16_384 - idx],
        2 => -QUARTER_SINE[idx],
        _ => -QUARTER_SINE[16_384 - idx],
    }
}

pub fn sin(angle: f64) -> f32 {
    step_sine((angle * STEPS_PER_RADIAN).round() as i64)
}

pub fn cos(angle: f64) -> f32 {
    step_sine(((angle * STEPS_PER_RADIAN).round() as i64).wrapping_add(16_384))
}

#[cfg(test)]
mod tests {
    #[test]
    fn table_matches_libm_for_all_steps() {
        for step in 0..65_536i64 {
            let expected = ((step as f64 * std::f64::consts::TAU / 65536.0).sin() as f32).to_bits();
            assert_eq!(super::step_sine(step).to_bits(), expected, "step {step}");
        }
    }

    #[test]
    fn matches_vanilla() {
        let Ok(dir) = std::env::var("GLOWBERRY_FEATURE_PROBE") else {
            return;
        };
        let text = std::fs::read_to_string(format!("{dir}/mth.txt")).unwrap();
        let mut checked = 0;
        for line in text.lines().filter(|l| l.starts_with("trig ")) {
            let fields: Vec<i64> = line[5..]
                .split(' ')
                .filter(|f| *f != ":")
                .map(|f| f.parse().unwrap())
                .collect();
            let angle = f64::from_bits(fields[0] as u64);
            assert_eq!(super::sin(angle).to_bits(), fields[1] as u32, "sin {angle}");
            assert_eq!(super::cos(angle).to_bits(), fields[2] as u32, "cos {angle}");
            checked += 1;
        }
        assert!(checked > 1000);
    }
}
