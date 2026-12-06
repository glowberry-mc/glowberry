//! Minecraft's sine and cosine: the angle is quantised to one of 65,536
//! steps a turn and the result rounded to single precision. Carvers steer by
//! them, so their exact values decide where tunnels go.

const STEPS_PER_RADIAN: f64 = 10430.378350470453;

fn step_sine(step: i64) -> f32 {
    ((step & 0xFFFF) as f64 * std::f64::consts::TAU / 65536.0).sin() as f32
}

pub fn sin(angle: f64) -> f32 {
    step_sine((angle * STEPS_PER_RADIAN) as i64)
}

pub fn cos(angle: f64) -> f32 {
    step_sine((angle * STEPS_PER_RADIAN + 16384.0) as i64)
}

#[cfg(test)]
mod tests {
    #[test]
    fn matches_vanilla() {
        let Ok(dir) = std::env::var("PATINAMC_FEATURE_PROBE") else {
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
