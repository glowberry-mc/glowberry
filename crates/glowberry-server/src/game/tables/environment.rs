//! The environment attributes used by number providers and predicates.
//! Resolve the key once when reading a definition. Sample at the roll's origin.
use glowberry_data::{
    BiomeClimate, StaticRegistry, spawns,
    villagers::{self, Activity},
};

use super::{
    Scene,
    decode::{
        Decoded, Map, double, flag, identifier, integer, list, plain, text, unknown_type,
        unsupported,
    },
};
use crate::{
    world::timelines::daylight,
    world::{Dimension, chunk::ChunkPos, sky},
};

type Sample<T> = fn(&Scene<'_>) -> T;

pub(super) fn key(map: Map<'_>) -> Decoded<&'static str> {
    const REGISTRY: &str = "minecraft:environment_attribute";
    let name = identifier(text(map.need("attribute")?)?)?;
    let registry = StaticRegistry::get(REGISTRY).unwrap();
    registry
        .id_of(&name)
        .map(|i| registry.entries[i as usize])
        .ok_or_else(|| unknown_type(REGISTRY, &name))
}

fn day(scene: &Scene<'_>) -> i64 {
    scene.world.day_time().rem_euclid(24_000)
}

fn overworld(scene: &Scene<'_>) -> bool {
    scene.world.dimension().environment() == Dimension::Overworld
}

fn biome(scene: &Scene<'_>) -> Option<u16> {
    let pos = scene.origin.map(|v| v.floor() as i32);
    let [x, _, z] = pos;
    scene.world.loaded(ChunkPos {
        x: x >> 4,
        z: z >> 4,
    })?;
    Some(scene.world.biome(pos))
}

fn climate(scene: &Scene<'_>) -> Option<BiomeClimate> {
    BiomeClimate::get(biome(scene)?)
}

// The day track runs from noon to noon. The command samples the cubic
// Bézier once its time is within a hundred-thousandth of a day. Solving
// it to convergence changes the integer result at 21062 ticks.
fn degrees(scene: &Scene<'_>) -> f32 {
    let x = (day(scene) - 6000).rem_euclid(24000) as f32 / 24000.;
    let curve = |first: f32, second: f32| {
        let a = 3. * first;
        let b = 3. * second - 2. * a;
        let c = 1. - (a + b);
        move |t: f32| (((c * t + b) * t + a) * t, (3. * c * t + 2. * b) * t + a)
    };
    let clock = curve(0.362, 0.638);
    let mut t = x;
    for _ in 0..2 {
        let (time, slope) = clock(t);
        if (time - x).abs() < 0.00001 {
            break;
        }
        t -= (time - x) / slope;
    }
    360. * curve(0.241, 0.759)(t).0
}

fn light(scene: &Scene<'_>) -> f32 {
    match scene.world.dimension().environment() {
        Dimension::Nether => 4.,
        Dimension::End => 15.,
        _ => scene.world.sky_level(),
    }
}

pub(super) fn number(key: &str) -> Decoded<Sample<f32>> {
    Ok(match plain(key) {
        "gameplay/sky_light_level" => light,
        "gameplay/surface_slime_spawn_chance" => |s| {
            if overworld(s) {
                spawns::surface_slime_chance(s.world.day_time())
            } else {
                0.
            }
        },
        "gameplay/creature_world_gen_spawn_probability" => {
            |s| biome(s).map_or(0.1, |id| spawns::creatures(id).probability)
        }
        "gameplay/turtle_egg_hatch_chance" => |s| {
            if overworld(s) && sky::eggs_ripen(day(s)) {
                1.
            } else {
                0.002
            }
        },
        "gameplay/cat_waking_up_gift_chance" => |s| {
            if overworld(s) && !(362..23667).contains(&day(s)) {
                0.7
            } else {
                0.
            }
        },
        "audio/music_volume" => |_| 1.,
        "visual/cloud_fog_end_distance" => |_| 2048.,
        "visual/cloud_height" => |_| 192.33,
        "visual/fog_end_distance" => |s| {
            if s.world.dimension().environment() == Dimension::Nether {
                96.
            } else {
                1024.
            }
        },
        "visual/fog_start_distance" => |s| {
            if s.world.dimension().environment() == Dimension::Nether {
                10.
            } else {
                0.
            }
        },
        "visual/sky_fog_end_distance" => |_| 512.,
        "visual/water_fog_end_distance" => |_| 96.,
        "visual/water_fog_start_distance" => |_| -8.,
        "visual/sky_light_factor" => |s| {
            if overworld(s) {
                let factor = daylight(day(s), spawns::sky_light_factor());
                (0..s.world.extra_days()).fold(factor, |value, _| value * factor)
            } else {
                0.
            }
        },
        "visual/star_brightness" => |s| {
            if overworld(s) {
                daylight(day(s), spawns::star_brightness())
            } else {
                0.
            }
        },
        "visual/moon_angle" => |s| {
            if overworld(s) { 180. + degrees(s) } else { 0. }
        },
        "visual/star_angle" | "visual/sun_angle" => |s| {
            if overworld(s) { degrees(s) } else { 0. }
        },
        _ => return Err(format!("{key} cannot be converted to a float")),
    })
}

pub(super) enum Check {
    Composite(spawns::EnvironmentMatches),
    Phase(&'static str),
    Activity {
        baby: bool,
        expected: Option<Activity>,
    },
    Flag(Sample<bool>, bool),
    Number(Sample<f32>, f32),
    Colour(&'static str, [f32; 4]),
}

impl Check {
    pub(super) fn matches(&self, scene: &Scene<'_>) -> bool {
        match self {
            Self::Composite(matches) => {
                matches.at(scene.world.dimension().environment() as usize, || {
                    scene
                        .world
                        .environment_biome(scene.origin.map(|v| v.floor() as i32))
                })
            }
            Self::Phase(expected) => {
                let phase = if overworld(scene) {
                    spawns::moon_phase(scene.world.day_time())
                } else {
                    "full_moon"
                };
                phase == *expected
            }
            Self::Activity { baby, expected } => {
                Some(villagers::activity(scene.world.day_time(), *baby)) == *expected
            }
            Self::Flag(get, value) => get(scene) == *value,
            Self::Number(get, value) => get(scene) == *value,
            Self::Colour(key, value) => {
                spawns::environment_colour(
                    key,
                    scene.world.dimension().environment() as usize,
                    biome(scene),
                    day(scene),
                    scene.world.extra_days(),
                ) == Some(*value)
            }
        }
    }
}

pub(super) fn check(map: Map<'_>) -> Decoded<Check> {
    let key = key(map)?;
    let value = map.need("value")?;
    let sample: Sample<bool> = match plain(key) {
        "gameplay/fast_lava" => |s| s.world.dimension().settings().fast_lava,
        "gameplay/can_start_raid" => |s| s.world.dimension().settings().can_start_raid,
        "gameplay/water_evaporates" => |s| s.world.dimension().settings().water_evaporates,
        "gameplay/piglins_zombify" => |s| s.world.dimension().environment() != Dimension::Nether,
        "gameplay/respawn_anchor_works" => {
            |s| s.world.dimension().environment() == Dimension::Nether
        }
        "gameplay/nether_portal_spawns_piglin" | "visual/has_sky_occluder" => overworld,
        "gameplay/increased_fire_burnout" => {
            |s| climate(s).is_some_and(|c| c.increased_fire_burnout)
        }
        "gameplay/snow_golem_melts" => |s| {
            s.world.dimension().settings().snow_golem_melts
                || climate(s).is_some_and(|c| c.melts_snow_golems)
        },
        "gameplay/can_pillager_patrol_spawn" => {
            |s| s.world.patrol_allowed(climate(s).is_none_or(|c| c.patrols))
        }
        "audio/firefly_bush_sounds" => |s| overworld(s) && crate::block::night_active(day(s)),
        "gameplay/creaking_active" => |s| s.world.creaking_active(),
        "gameplay/eyeblossom_open" => |s| {
            s.world
                .eyeblossom_open(overworld(s) && crate::block::night_active(day(s)))
        },
        "gameplay/bees_stay_in_hive" => |s| s.world.bees_stay_in_hive(),
        "gameplay/monsters_burn" => |s| overworld(s) && s.world.monsters_burn(),
        _ => {
            if let Ok(read) = number(key) {
                let expected = double(value)? as f32;
                if plain(key) == "gameplay/creature_world_gen_spawn_probability"
                    && !(0.0..=0.9999999).contains(&expected)
                {
                    return Err(format!("{expected:?} is not in range [0.0; 0.9999999]"));
                }
                return Ok(Check::Number(read, expected));
            }
            match plain(key) {
                name if name.ends_with("_color") || name == "visual/block_light_tint" => {
                    let alpha =
                        matches!(name, "visual/cloud_color" | "visual/sunrise_sunset_color");
                    let packed = match value.as_str() {
                        Some(input) => input
                            .strip_prefix('#')
                            .filter(|s| s.len() == if alpha { 8 } else { 6 })
                            .and_then(|s| u32::from_str_radix(s, 16).ok())
                            .ok_or("Expected a hex colour")?,
                        None => integer(value)? as u32,
                    };
                    let rgb = if alpha { packed } else { packed & 0xffffff };
                    return Ok(Check::Colour(
                        key,
                        rgb.to_be_bytes().map(|c| f32::from(c) / 255.),
                    ));
                }
                "visual/moon_phase" => {
                    let phase = value.as_str().ok_or("Not a string")?;
                    return spawns::MOON_PHASES
                        .iter()
                        .find(|&&p| p == phase)
                        .map(|p| Check::Phase(p))
                        .ok_or_else(|| format!("Unknown element name: {phase}"));
                }
                "gameplay/baby_villager_activity" | "gameplay/villager_activity" => {
                    let name = value.as_str().ok_or("Not a string")?;
                    super::decode::entry("minecraft:activity", value)?;
                    let expected = Activity::from_name(&identifier(name)?);
                    return Ok(Check::Activity {
                        baby: plain(key) == "gameplay/baby_villager_activity",
                        expected,
                    });
                }
                "visual/ambient_particles" => {
                    let empty = list(value)?.is_empty();
                    return Ok(Check::Composite(spawns::EnvironmentMatches::new(
                        key,
                        empty,
                        |v| equivalent(key, v, value),
                    )));
                }
                "visual/default_dripstone_particle" => {
                    let particle = Map::of(value)?.kind()?;
                    super::decode::entry("minecraft:particle_type", Map::of(value)?.need("type")?)?;
                    return Ok(Check::Composite(spawns::EnvironmentMatches::new(
                        key,
                        particle == "minecraft:dripping_dripstone_water",
                        |v| v.as_compound().and_then(|map| map.str("type")) == Some(&particle),
                    )));
                }
                "gameplay/bed_rule"
                | "gameplay/straw_bed_rule"
                | "audio/ambient_sounds"
                | "audio/background_music"
                | "gameplay/natural_mob_spawns" => {
                    let fields = Map::of(value)?;
                    return Ok(Check::Composite(spawns::EnvironmentMatches::new(
                        key,
                        fields.fields.is_empty(),
                        |v| equivalent(key, v, value),
                    )));
                }
                _ => {
                    Map::of(value)?;
                }
            }
            return Err(unsupported(key));
        }
    };
    let expected = flag(value)?;
    Ok(Check::Flag(sample, expected))
}

/// Compare the decoded fields of a composite attribute. Only registry ids
/// accept an implicit namespace, never text such as a translation key.
fn equivalent(field: &str, a: &glowberry_nbt::Tag, b: &glowberry_nbt::Tag) -> bool {
    use glowberry_nbt::{Compound, Tag};

    fn fields_match(field: &str, a: &Compound, b: &Compound, compare: bool) -> bool {
        a.iter().all(|(key, value)| {
            let other = if field == "spawn_costs" {
                b.iter()
                    .find(|(id, _)| plain(id) == plain(key))
                    .map(|(_, v)| v)
            } else {
                b.get(key)
            };
            match other {
                Some(other) => !compare || equivalent(key, value, other),
                None => match key {
                    "destroy_on_use" | "destroy_on_leave" | "replace_current_music" => {
                        value.as_bool() == Some(false)
                    }
                    "spawn_costs" | "spawns_by_category" => {
                        value.as_compound().is_some_and(Compound::is_empty)
                    }
                    _ => false,
                },
            }
        })
    }

    match (a, b) {
        (Tag::Compound(a), Tag::Compound(b)) => {
            fields_match(field, a, b, true) && fields_match(field, b, a, false)
        }
        (Tag::List(a), Tag::List(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| equivalent(field, x, y))
        }
        _ if field == "probability" => a.as_float().is_some() && a.as_float() == b.as_float(),
        _ if matches!(field, "type" | "sound" | "loop") => a
            .as_str()
            .zip(b.as_str())
            .is_some_and(|(x, y)| plain(x) == plain(y)),
        _ if a.as_double().is_some() => a.as_double() == b.as_double(),
        _ => a == b,
    }
}
