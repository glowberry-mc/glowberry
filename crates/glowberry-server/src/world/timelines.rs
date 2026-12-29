//! Additional tracks supplied by the active game test, in definition order.
use super::{World, sky};
use glowberry_data::spawns;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Flag {
    MonstersBurn,
    BeesStayInHive,
    CreakingActive,
    EyeblossomOpen,
    Patrol,
}

pub(crate) enum Timeline {
    Day,
    EarlyGame,
    Flag {
        key: Flag,
        clock: u32,
        period: Option<i64>,
        frames: Box<[(i64, bool)]>,
    },
    Light {
        clock: u32,
        period: Option<i64>,
        frames: Box<[(i64, f32)]>,
        multiply: bool,
        constant: bool,
    },
}

impl World {
    pub(crate) fn set_test_timelines(&mut self, tracks: std::sync::Arc<[Timeline]>) {
        let dimension = self.dimension();
        let test = self
            .state_mut()
            .test_settings
            .as_mut()
            .expect("running test");
        test.timelines = Some((dimension, tracks));
        self.settle_sky();
    }

    pub(super) fn tracks(&self) -> &[Timeline] {
        self.state()
            .test_settings
            .as_ref()
            .and_then(|s| s.timelines.as_ref())
            .filter(|(dimension, _)| *dimension == self.dimension())
            .map_or(&[], |(_, tracks)| tracks.as_ref())
    }

    fn timeline_flag(&self, key: Flag, base: bool) -> bool {
        let mut value = base;
        for track in self.tracks() {
            match track {
                Timeline::Flag {
                    key: attr,
                    clock,
                    period,
                    frames,
                } if *attr == key => {
                    let time = self.clock(*clock).total_ticks;
                    let tick = period.map_or(time, |p| time.rem_euclid(p));
                    let next = frames.partition_point(|&(t, _)| t <= tick);
                    let index = next.checked_sub(1).unwrap_or_else(|| {
                        if period.is_some() {
                            frames.len() - 1
                        } else {
                            0
                        }
                    });
                    value = frames[index].1;
                }
                Timeline::Day => match key {
                    Flag::Patrol => (),
                    Flag::EyeblossomOpen => value = base,
                    _ => value |= base,
                },
                Timeline::EarlyGame if key == Flag::Patrol => {
                    value &= self.day_time() >= spawns::patrol_start()
                }
                _ => (),
            }
        }
        value
    }

    pub(crate) fn monsters_burn(&self) -> bool {
        self.timeline_flag(
            Flag::MonstersBurn,
            !(12542..23460).contains(&self.day_time().rem_euclid(24000)),
        )
    }

    pub(crate) fn bees_stay_in_hive(&self) -> bool {
        self.timeline_flag(
            Flag::BeesStayInHive,
            !self.dimension().has_fixed_time()
                && (12542..23460).contains(&self.day_time().rem_euclid(24000)),
        )
    }

    pub(crate) fn creaking_active(&self) -> bool {
        self.timeline_flag(
            Flag::CreakingActive,
            !self.dimension().has_fixed_time() && crate::block::night_active(self.day_time()),
        )
    }

    pub(crate) fn eyeblossom_open(&self, open: bool) -> bool {
        self.timeline_flag(Flag::EyeblossomOpen, open)
    }

    pub(crate) fn patrol_allowed(&self, biome_allows: bool) -> bool {
        self.timeline_flag(
            Flag::Patrol,
            biome_allows
                && (self.dimension().has_fixed_time() || self.day_time() >= spawns::patrol_start()),
        )
    }

    // The other stock tracks replace, OR, AND or take the maximum of
    // values already supplied by the same clock. Only products compound.
    pub(crate) fn extra_days(&self) -> usize {
        self.tracks()
            .iter()
            .filter(|t| matches!(t, Timeline::Day))
            .count()
    }

    pub(crate) fn sky_level(&self) -> f32 {
        let share = daylight(self.day_time(), spawns::overworld_sky_light());
        let mut level = 15. * share;
        for track in self.tracks() {
            match track {
                Timeline::Day => level *= share,
                Timeline::Flag { .. } | Timeline::EarlyGame => (),
                Timeline::Light {
                    clock,
                    frames,
                    period,
                    multiply,
                    constant,
                } => {
                    let time = self.clock(*clock).total_ticks;
                    let value = sample(time, frames, *period, *constant);
                    if *multiply {
                        level *= value;
                    } else {
                        level = value;
                    }
                }
            }
        }
        level.clamp(0., 15.)
    }

    pub(crate) fn live_shade(&self) -> u8 {
        if self.dimension().has_fixed_time() {
            return self.sky_darken();
        }
        let rain = self.rain_level();
        let storm = self.thunder_level() * rain;
        if self.tracks().is_empty() {
            sky_darken(self.day_time(), rain, storm)
        } else {
            sky::darken_light(self.sky_level() / 15., rain, storm)
        }
    }
}

pub(crate) fn sky_darken(time: i64, rain: f32, thunder: f32) -> u8 {
    sky::darken_light(daylight(time, spawns::overworld_sky_light()), rain, thunder)
}

pub(crate) fn daylight(time: i64, frames: &[(i64, f32)]) -> f32 {
    sample(time, frames, Some(24_000), false)
}

fn sample(time: i64, frames: &[(i64, f32)], period: Option<i64>, constant: bool) -> f32 {
    let time = period.map_or(time, |p| time.rem_euclid(p));
    let (first, a) = frames[0];
    let (last, b) = frames[frames.len() - 1];
    let next = frames.partition_point(|&(tick, _)| tick <= time);
    let ((from, start), (to, end)) = if next == 0 {
        let Some(p) = period else { return a };
        ((last - p, b), (first, a))
    } else if next == frames.len() {
        let Some(p) = period else { return b };
        ((last, b), (first + p, a))
    } else {
        (frames[next - 1], frames[next])
    };
    if constant {
        return start;
    }
    let progress = (time - from) as f32 / (to - from) as f32;
    start + (end - start) * progress
}
