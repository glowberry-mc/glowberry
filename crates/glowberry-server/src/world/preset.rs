//! Which generator each dimension of a world has, as `level-type` asks for a
//! new one and as `world_gen_settings.dat` keeps it.
//!
//! The saved file always wins: vanilla writes it once and never goes back to
//! `server.properties`. Checked against `tools/preset-probe settings`.

use std::sync::Arc;

use glowberry_anvil::gen_settings::{WorldGenSettings, noise_generator, single_biome_generator};
use glowberry_data::{SyncedRegistry, block};
use glowberry_nbt::Compound;
use glowberry_terrain::{Preset, Shape};

use super::{
    Dimension, WORLD_VERSION,
    debug::DebugGenerator,
    flat::FlatGenerator,
    generation::{self, Nether, Overworld, Quick, Terrain},
};
use crate::config::{Config, LevelType};

/// One dimension's generator.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Source {
    /// The terrain vanilla gives the dimension. Only the overworld's can be
    /// anything but the default preset.
    Noise(Preset),
    #[cfg(not(target_arch = "wasm32"))]
    Custom(Preset, Option<Box<serde_json::Value>>),
    Flat(FlatGenerator),
    Debug,
}

/// The generators of the overworld, the Nether and the End.
pub(crate) type Sources = [Source; 3];

const SHAPES: [(Shape, &str); 3] = [
    (Shape::Normal, "minecraft:overworld"),
    (Shape::Amplified, "minecraft:amplified"),
    (Shape::LargeBiomes, "minecraft:large_biomes"),
];

fn biomes() -> &'static SyncedRegistry {
    SyncedRegistry::get("minecraft:worldgen/biome").expect("vanilla has biomes")
}

/// The generators a new world gets.
pub(crate) fn chosen(config: &Config) -> Result<Sources, String> {
    let shaped = |shape| Source::Noise(Preset { shape, biome: None });
    let overworld = match config.level_type {
        LevelType::Normal => shaped(Shape::Normal),
        LevelType::Amplified => shaped(Shape::Amplified),
        LevelType::LargeBiomes => shaped(Shape::LargeBiomes),
        // Vanilla has no way to ask for another biome.
        LevelType::SingleBiomeSurface => Source::Noise(Preset {
            shape: Shape::Normal,
            biome: Some(
                biomes()
                    .id_of("minecraft:plains")
                    .expect("vanilla has plains") as u16,
            ),
        }),
        LevelType::Flat => Source::Flat(FlatGenerator::from_json(&config.generator_settings)?),
        LevelType::Debug => Source::Debug,
        LevelType::FlatAllDimensions => {
            let flat = |dimension: Dimension, biome, layers: &[_]| {
                Source::Flat(FlatGenerator::plain(biome, layers, dimension.height()))
            };
            return Ok([
                flat(
                    Dimension::Overworld,
                    "minecraft:desert",
                    &[(block::BEDROCK, 1), (block::SANDSTONE, 67)],
                ),
                flat(
                    Dimension::Nether,
                    "minecraft:basalt_deltas",
                    &[(block::BEDROCK, 1), (block::BASALT, 3)],
                ),
                flat(
                    Dimension::End,
                    "minecraft:the_end",
                    &[(block::BEDROCK, 1), (block::END_STONE, 3)],
                ),
            ]);
        }
    };
    Ok([overworld, Source::OWN, Source::OWN])
}

/// The settings to save for a new world.
pub(crate) fn settings(sources: &Sources, seed: i64, structures: bool) -> WorldGenSettings {
    let mut settings =
        WorldGenSettings::new(seed, WorldGenSettings::normal_overworld(), WORLD_VERSION)
            .with_structures(structures);
    for (dimension, source) in Dimension::ALL.into_iter().zip(sources) {
        if *source != Source::OWN {
            settings.set_generator(dimension.id(), source.save());
        }
    }
    settings
}

/// The generators a saved world was made with.
pub(crate) fn saved(settings: &WorldGenSettings) -> Result<Sources, String> {
    let read = |dimension: Dimension| {
        let Some(entry) = settings.dimension(dimension.id()) else {
            // Vanilla can't open a world without an overworld either.
            return if dimension == Dimension::Overworld {
                Err("the world has no overworld generator".to_owned())
            } else {
                Ok(Source::OWN)
            };
        };
        let generator = entry
            .compound("generator")
            .ok_or_else(|| format!("{} has no generator", dimension.id()))?;
        Source::read(dimension, generator)
    };
    Ok([
        read(Dimension::Overworld)?,
        read(Dimension::Nether)?,
        read(Dimension::End)?,
    ])
}

/// What the world has to keep of the Nether and the End, which open later.
/// Nothing if both have vanilla's usual terrain.
pub(crate) fn others([_, nether, end]: Sources) -> Option<Box<[Source; 2]>> {
    let others = [nether, end];
    (others != [Source::OWN, Source::OWN]).then(|| Box::new(others))
}

impl Source {
    pub const OWN: Self = Self::Noise(Preset {
        shape: Shape::Normal,
        biome: None,
    });

    pub fn is_flat(&self) -> bool {
        matches!(self, Self::Flat(_))
    }

    /// Reads a dimension's `generator` compound.
    pub fn read(dimension: Dimension, generator: &Compound) -> Result<Self, String> {
        let unsupported = |what: String| {
            Err(format!(
                "{} has a generator Glowberry can't run yet: {what}. It runs the ones vanilla's \
                 own world types use",
                dimension.id()
            ))
        };
        match generator.str("type") {
            Some("minecraft:flat") => {
                let Some(settings) = generator.compound("settings") else {
                    return unsupported("a flat world without settings".into());
                };
                FlatGenerator::from_settings(settings, dimension.height())
                    .map(Self::Flat)
                    .or_else(|e| unsupported(format!("a flat world with {e}")))
            }
            Some("minecraft:debug") => Ok(Self::Debug),
            Some("minecraft:noise") => {
                let Some(name) = generator.str("settings") else {
                    return unsupported("noise settings of its own".into());
                };
                let source = generator.compound("biome_source");
                let kind = source.and_then(|source| source.str("type"));
                let preset = source.and_then(|source| source.str("preset"));
                let biomes = match (kind, preset) {
                    (Some("minecraft:multi_noise"), Some(preset)) => preset,
                    (Some(kind), _) => kind,
                    (None, _) => "none",
                };
                let shape = SHAPES.iter().find(|(_, id)| *id == name);
                match (dimension, shape, name, biomes) {
                    (Dimension::Overworld, Some(&(shape, _)), _, "minecraft:overworld") => {
                        Ok(Self::Noise(Preset { shape, biome: None }))
                    }
                    (Dimension::Overworld, Some(&(shape, _)), _, "minecraft:fixed") => {
                        let name = source.and_then(|source| source.str("biome")).unwrap_or("");
                        match self::biomes().id_of(name) {
                            Some(biome) => Ok(Self::Noise(Preset {
                                shape,
                                biome: Some(biome as u16),
                            })),
                            None => unsupported(format!("the unknown biome {name:?}")),
                        }
                    }
                    (Dimension::Nether, _, "minecraft:nether", "minecraft:nether")
                    | (Dimension::End, _, "minecraft:end", "minecraft:the_end") => Ok(Self::OWN),
                    _ => unsupported(format!("{name} terrain with {biomes} biomes")),
                }
            }
            kind => unsupported(format!("type {}", kind.unwrap_or("unknown"))),
        }
    }

    /// The `generator` compound vanilla saves. Only the overworld's noise
    /// ever needs one of its own.
    pub fn save(&self) -> Compound {
        match self {
            Self::Noise(Preset { shape, biome }) => {
                let (_, settings) = SHAPES.iter().find(|(s, _)| s == shape).unwrap();
                match biome {
                    Some(biome) => {
                        single_biome_generator(settings, biomes().entries[usize::from(*biome)])
                    }
                    None => noise_generator(settings, "minecraft:overworld"),
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Self::Custom(..) => unreachable!("pack dimensions are never written to the preset"),
            Self::Flat(flat) => flat.settings(),
            Self::Debug => Compound::new().with("type", "minecraft:debug"),
        }
    }

    /// Gets the generator ready to make a dimension's chunks.
    pub fn terrain(&self, dimension: Dimension, seed: i64, structures: bool) -> Terrain {
        match (self, dimension.terrain()) {
            (Self::Flat(flat), _) => Terrain::flat(flat.clone(), seed, structures),
            (Self::Debug, _) => Terrain::Quick(Quick::Debug(DebugGenerator::new(dimension))),
            #[cfg(not(target_arch = "wasm32"))]
            (Self::Custom(preset, settings), Dimension::Overworld) => {
                let mut generator = match settings {
                    Some(settings) => {
                        glowberry_terrain::Generator::with_settings(seed, *preset, settings)
                    }
                    None => glowberry_terrain::Generator::with_preset(seed, *preset),
                };
                if let Some(list) = dimension.biomes() {
                    list.apply(&mut generator)
                }
                Terrain::Normal(Arc::new(Overworld::with_generator(
                    seed, structures, *preset, generator,
                )))
            }
            (Self::Noise(preset), Dimension::Overworld) => {
                Terrain::Normal(Arc::new(Overworld::with_preset(seed, structures, *preset)))
            }
            (Self::Noise(_), Dimension::Nether) => {
                Terrain::Nether(Arc::new(Nether::new(seed, structures)))
            }
            (Self::Noise(_), Dimension::End) => {
                Terrain::End(Arc::new(generation::End::new(seed, structures)))
            }
            _ => unreachable!("terrain resolved at registration"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use glowberry_terrain::Estimate;

    use super::*;
    use crate::world::{World, spawn};

    fn json(text: &str) -> FlatGenerator {
        FlatGenerator::from_json(text).unwrap()
    }

    /// Vanilla corrects what it can and drops the rest, one layer at a time.
    #[test]
    fn flat_settings_are_corrected() {
        for settings in ["{}", r#"{"layers":7,"biome":"minecraft:desert"}"#] {
            assert_eq!(json(settings), FlatGenerator::classic(), "{settings}");
        }
        let flat = json(
            r#"{"biome":"nowhere","features":"true","layers":[
                {"block":"stone","height":2.9},
                {"block":"minecraft:stone","height":4065},
                {"block":"minecraft:stone","height":-1},
                {"block":"minecraft:nothing","height":1},
                {"height":1},
                "stone",
                {"block":"minecraft:dirt","height":4294967299}
            ],"structure_overrides":"villages"}"#,
        );
        let expected = json(
            r#"{"biome":"minecraft:plains","layers":[
                {"block":"minecraft:stone","height":2},
                {"block":"minecraft:dirt","height":3}
            ],"structure_overrides":"minecraft:villages"}"#,
        );
        assert_eq!(flat, expected);
        assert_eq!(flat.spawn_height(), -59);
    }

    /// From `flat_wide_heights` of `tools/preset-probe`.
    #[test]
    fn heights_wrap_round_as_in_vanilla() {
        for (written, height) in [
            ("9223372036854775811", 3),
            ("-9223372036854775805", 3),
            ("18446744073709551619.9", 3),
            ("1.8446744073709551621e19", 5),
            ("1e40", 0),
            ("1e-400", 0),
            ("1e99999999999999999999", 0),
            ("5e0", 5),
        ] {
            let layer =
                |height: &str| format!(r#"{{"layers":[{{"block":"stone","height":{height}}}]}}"#);
            assert_eq!(
                json(&layer(written)),
                json(&layer(&height.to_string())),
                "{written}"
            );
        }
    }

    /// Too much is refused before anything is saved. Worlds that don't read
    /// the settings start whatever they hold.
    #[test]
    fn oversized_settings_never_reach_a_world() {
        let many = |key: &str, one: &str, count| {
            let list = vec![one; count].join(",");
            let layers = r#""layers":[{"block":"stone","height":1}]"#;
            format!(r#"{{{layers},"{key}":[{list}]}}"#)
        };
        let layer = r#"{"block":"stone","height":0}"#;
        assert!(FlatGenerator::from_json(&many("layers", layer, 4064)).is_ok());

        let dir = std::env::temp_dir().join(format!("glowberry-oversized-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let config = |level_type, settings: &str| Config {
            world: dir.clone(),
            level_type,
            generator_settings: settings.into(),
            ..Config::default()
        };
        let long = many("layers", layer, 60_000);
        for (settings, named) in [
            (many("layers", layer, 4065), "4065 layers"),
            (long.clone(), "bytes long"),
            (
                many("structure_overrides", r#""villages""#, 257),
                "257 structure_overrides",
            ),
        ] {
            let error = World::open(&config(LevelType::Flat, &settings))
                .err()
                .expect("a refusal");
            assert!(error.contains(named), "{error}");
            assert!(!dir.join("data").exists() && !dir.join("level.dat").exists());
        }
        World::open(&config(LevelType::Normal, &long))
            .unwrap()
            .shutdown();
        World::open(&config(LevelType::Flat, &long))
            .unwrap()
            .shutdown();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn layers_past_the_sky_are_cut_off() {
        let layer = r#"{"block":"minecraft:stone","height":4064}"#;
        let flat = json(&format!(r#"{{"layers":[{}]}}"#, vec![layer; 600].join(",")));
        assert_eq!(flat.spawn_height(), 320);
        assert_eq!(flat.generate().block(0, 319, 0), block::STONE);
        assert!(flat.column().iter().all(|block| *block == Estimate::Solid));
    }

    #[test]
    fn every_level_type_reads_back() {
        let flat = r#"{"layers":[{"block":"minecraft:grass_block","height":1}],"features":true}"#;
        for level_type in [
            LevelType::Normal,
            LevelType::Flat,
            LevelType::LargeBiomes,
            LevelType::Amplified,
            LevelType::SingleBiomeSurface,
            LevelType::FlatAllDimensions,
            LevelType::Debug,
        ] {
            let config = Config {
                level_type,
                generator_settings: flat.into(),
                ..Config::default()
            };
            let sources = chosen(&config).unwrap();
            let settings = settings(&sources, 42, true);
            assert_eq!(saved(&settings).unwrap(), sources, "{level_type:?}");
        }
    }

    #[test]
    fn a_generator_of_a_pack_is_refused() {
        let mut own = settings(&[Source::OWN, Source::OWN, Source::OWN], 42, true);
        for (generator, named) in [
            (
                noise_generator("custom:hills", "minecraft:overworld"),
                "custom:hills",
            ),
            (
                noise_generator("minecraft:caves", "minecraft:overworld"),
                "minecraft:caves",
            ),
            (
                single_biome_generator("minecraft:overworld", "custom:swamp"),
                "custom:swamp",
            ),
            (Compound::new().with("type", "custom:maze"), "custom:maze"),
        ] {
            own.set_generator("minecraft:overworld", generator);
            let error = saved(&own).unwrap_err();
            assert!(error.contains(named), "{error}");
        }
    }

    fn cases() -> Vec<PathBuf> {
        let Some(directory) = std::env::var_os("GLOWBERRY_PRESET_PROBE") else {
            return Vec::new();
        };
        let cases: Vec<_> = std::fs::read_dir(directory)
            .unwrap()
            .map(|case| case.unwrap().path())
            .filter(|case| case.is_dir())
            // Left by the tools, the second when they are handed a jar.
            .filter(|case| !case.ends_with("logs") && !case.ends_with("bundle"))
            .collect();
        assert!(!cases.is_empty());
        cases
    }

    /// Each world type and `generator-settings` of `tools/preset-probe
    /// settings`: what is saved, and what a flat dimension tells structures.
    #[test]
    fn settings_match_vanilla() {
        for case in cases() {
            let name = case.file_name().unwrap().to_string_lossy().into_owned();
            let config = Config::from_file(&case.join("server.properties"));
            let path = case.join("world_gen_settings.dat");
            let Ok((expected, _)) = glowberry_anvil::world_state::read_saved_data(&path)
                .map(|data| data.unwrap_or_default())
            else {
                panic!("{name}: unreadable");
            };
            if !path.exists() {
                assert!(config.is_err(), "{name} should not start");
                continue;
            }
            let config = config.unwrap_or_else(|e| panic!("{name}: {e}"));
            let sources = chosen(&config).unwrap();
            let settings = settings(&sources, config.seed.unwrap(), config.generate_structures);
            // The bonus chest isn't in server.properties.
            let mut expected = expected;
            expected.insert("bonus_chest", false);
            assert_eq!(settings.data, expected, "{name}");
            assert_eq!(saved(&settings).unwrap(), sources, "{name}");
            flat_dimensions(&name, &case, &sources, config.seed.unwrap());
        }
    }

    fn flat_dimensions(name: &str, case: &Path, sources: &Sources, seed: i64) {
        let dump = std::fs::read_to_string(case.join("generators.txt")).unwrap();
        for part in dump.split("dimension ").skip(1) {
            let (id, facts) = part.split_once('\n').unwrap();
            let index = Dimension::ALL.iter().position(|d| d.id() == id).unwrap();
            let Source::Flat(flat) = &sources[index] else {
                continue;
            };
            let mut sets = Vec::new();
            for line in facts.lines() {
                let (key, value) = line.split_once(' ').unwrap_or((line, ""));
                let number = || value.parse::<i32>().unwrap();
                match key {
                    "sea_level" => assert_eq!(super::super::flat::SEA_LEVEL, number()),
                    "spawn_height" => assert_eq!(flat.spawn_height(), number(), "{name} {id}"),
                    "free_height" => {
                        let (kind, height) = value.split_once(' ').unwrap();
                        let count_fluid = kind.starts_with("WORLD_SURFACE");
                        assert_eq!(
                            flat.base_height(count_fluid),
                            height.parse::<i32>().unwrap(),
                            "{name} {id} {kind}"
                        );
                    }
                    "column" => {
                        let column = flat.column();
                        for (y, block) in value.split(' ').enumerate() {
                            let ours = column.get(y).copied().unwrap_or(Estimate::Air);
                            assert_eq!(
                                ours == Estimate::Solid,
                                block == "solid",
                                "{name} {id} {y}"
                            );
                        }
                    }
                    "set" => sets.push(value),
                    _ => {}
                }
            }
            let ours =
                glowberry_structures::Structures::flat(seed, flat.biome, flat.sets.as_deref());
            let mut ours: Vec<_> = ours.sets().collect();
            ours.sort_unstable();
            sets.sort_unstable();
            // Naming a set twice starts nothing twice.
            sets.dedup();
            assert_eq!(ours, sets, "{name} {id}");
        }
    }

    /// Spawn points from `tools/preset-probe spawns`.
    #[test]
    fn spawns_match_vanilla() {
        for case in cases() {
            let Ok(expected) = std::fs::read_to_string(case.join("spawn.txt")) else {
                continue;
            };
            let config = Config::from_file(&case.join("spawn.properties")).unwrap();
            let terrain = chosen(&config).unwrap()[0].terrain(
                Dimension::Overworld,
                config.seed.unwrap(),
                config.generate_structures,
            );
            let expected: Vec<i32> = expected
                .split_whitespace()
                .map(|n| n.parse().unwrap())
                .collect();
            let ours = spawn::of(&terrain);
            // On noise terrain vanilla can stand on a tree, and Glowberry
            // stands on the ground below it.
            let below_a_tree = matches!(terrain, Terrain::Normal(_))
                && [ours[0], ours[2]] == [expected[0], expected[2]]
                && (1..16).contains(&(expected[1] - ours[1]));
            assert!(
                ours[..] == expected || below_a_tree,
                "{}: {ours:?}, vanilla {expected:?}",
                case.display()
            );
        }
    }
}
