//! The overworld's sky through the day. The figures are the keyframes of the
//! `day` timeline the data generator writes (`timeline/day.json`), which is
//! where vanilla keeps them too.

use std::f32::consts::TAU;

/// The length of a day in ticks.
const DAY: i64 = 24_000;

/// The sky's light at night, as a share of the day's 15 levels.
const NIGHT: f32 = 4.0 / 15.0;

/// `gameplay/sky_light_level`: full from 133 to 11867, at its lowest from
/// 13670 to 22330, and a straight line in between.
fn light_share(ticks: i64) -> f32 {
    const DUSK: (i64, i64) = (11_867, 13_670);
    const DAWN: (i64, i64) = (22_330, DAY + 133);
    let ticks = ticks.rem_euclid(DAY);
    // Dawn runs past midnight, so the first ticks of a day belong to it.
    let late = if ticks < 133 { ticks + DAY } else { ticks };
    let along = |(from, to): (i64, i64), at: i64| (at - from) as f32 / (to - from) as f32;
    if (DUSK.0..DUSK.1).contains(&ticks) {
        1.0 + along(DUSK, ticks) * (NIGHT - 1.0)
    } else if (DUSK.1..=DAWN.0).contains(&ticks) {
        NIGHT
    } else if late > DAWN.0 {
        NIGHT + along(DAWN, late) * (1.0 - NIGHT)
    } else {
        1.0
    }
}

/// How many light levels the sky has lost to the hour and the weather.
pub fn darken(ticks: i64, rain: f32, thunder: f32) -> u8 {
    darken_light(light_share(ticks), rain, thunder * rain)
}

/// Apply weather to the day timeline's light share. Thunder here is already
/// scaled by rain, so only the remaining rain gets the ordinary rain factor.
pub fn darken_light(share: f32, rain: f32, storm: f32) -> u8 {
    const RAIN_LOSS: f32 = 5.0 / 16.0;
    const STORM_LOSS: f32 = 1.0 - (1.0 - RAIN_LOSS) * (1.0 - RAIN_LOSS);
    let weather = (1.0 - (rain - storm) * RAIN_LOSS) * (1.0 - storm * STORM_LOSS);
    let level = 15.0 * NIGHT + 15.0 * (share - NIGHT) * weather;
    (15.0 - level) as u8
}

/// `visual/sun_angle` in radians: none at noon, and once round by the next,
/// eased by the track's cubic Bézier curve.
pub fn sun_angle(ticks: i64) -> f32 {
    const CURVE: [f64; 4] = [0.362, 0.241, 0.638, 0.759];
    let bezier = |s: f64, first: f64, second: f64| {
        3.0 * (1.0 - s) * (1.0 - s) * s * first + 3.0 * (1.0 - s) * s * s * second + s * s * s
    };
    let through = (ticks - 6000).rem_euclid(DAY) as f64 / DAY as f64;
    // The curve gives time and angle by the same parameter: find the one
    // that lands on this time.
    let (mut low, mut high) = (0.0_f64, 1.0_f64);
    for _ in 0..40 {
        let middle = (low + high) / 2.0;
        if bezier(middle, CURVE[0], CURVE[2]) < through {
            low = middle;
        } else {
            high = middle;
        }
    }
    bezier((low + high) / 2.0, CURVE[1], CURVE[3]) as f32 * TAU
}

/// `gameplay/turtle_egg_hatch_chance` is certain for the hour before dawn.
pub fn eggs_ripen(ticks: i64) -> bool {
    (21_062..21_905).contains(&ticks.rem_euclid(DAY))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sky_darkens_as_vanilla_samples_show() {
        // What an inverted daylight detector under open sky reads in vanilla
        // at each time, which is the darkening itself.
        for (ticks, expected) in [
            (0, 0),
            (6000, 0),
            (12_030, 0),
            (12_031, 1),
            (12_600, 4),
            (13_100, 7),
            (13_700, 11),
            (18_000, 11),
            (22_400, 10),
            (23_000, 6),
            (23_900, 1),
        ] {
            assert_eq!(darken(ticks, 0.0, 0.0), expected, "at {ticks}");
        }
        // Noon in the daylight layout, 41 ticks into thunder over steady
        // rain and 41 ticks into clearing both together.
        assert_eq!(darken(6000, 1.0, 0.41), 3);
        assert_eq!(darken(6000, 0.59, 0.59), 2);
        // Settled rain and thunder at noon, at dusk and at night.
        assert_eq!(darken(6000, 1.0, 0.0), 3);
        assert_eq!(darken(6000, 1.0, 1.0), 5);
        assert_eq!(darken(12_500, 1.0, 0.0), 6);
        assert_eq!(darken(12_500, 1.0, 1.0), 7);
        assert_eq!(darken(18_000, 1.0, 1.0), 11);
    }
}
