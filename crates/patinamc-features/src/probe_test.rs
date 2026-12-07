//! Replays the probe's `places` experiments: each placed feature runs on
//! the same layered terrain with the same seed, and must leave exactly the
//! blocks vanilla left. The experiments are `tools/feature-probe/places/*.txt`;
//! the probe's output for `<name>.txt` is `$PATINAMC_FEATURE_PROBE/places/<name>.out`.

use std::collections::{BTreeMap, HashMap, VecDeque};

use patinamc_data::{BlockState, SyncedRegistry};
use patinamc_nbt::{Compound, Limits, read_disk_compound};
use serde_json::Value;

use crate::{
    block_entity::{default_data, with_metadata},
    data,
    feature::{Feature, Placed, Registries},
    provider::StateProvider,
    random::FeatureRandom,
};

/// Layers of blocks from the bottom of the world, the same in every column.
struct Layered {
    layers: Vec<BlockState>,
    changed: HashMap<[i32; 3], BlockState>,
    entities: BTreeMap<[i32; 3], Compound>,
    biome: u16,
}

impl Layered {
    fn new(spec: &str, biome: &str) -> Self {
        let mut layers = Vec::new();
        for layer in spec.split(',') {
            let (name, count) = layer.split_once('*').unwrap_or((layer, "1"));
            let state: BlockState = name
                .trim()
                .parse()
                .unwrap_or_else(|_| panic!("block {name}"));
            layers.extend(std::iter::repeat_n(state, count.parse().unwrap()));
        }
        let biomes = SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
        Self {
            layers,
            changed: HashMap::new(),
            entities: BTreeMap::new(),
            biome: biomes.id_of(biome).unwrap() as u16,
        }
    }

    fn layer(&self, y: i32) -> BlockState {
        usize::try_from(y + 64)
            .ok()
            .and_then(|i| self.layers.get(i).copied())
            .unwrap_or(patinamc_data::block::AIR)
    }
}

    fn block(&self, x: i32, y: i32, z: i32) -> BlockState {
        self.changed
            .get(&[x, y, z])
            .copied()
            .unwrap_or_else(|| self.layer(y))
    }

    fn set_block(&mut self, x: i32, y: i32, z: i32, state: BlockState) {
        if (-64..320).contains(&y) {
            if self.block(x, y, z).block() != state.block() {
                if let Some((id, data)) = default_data(state) {
                    self.set_block_entity([x, y, z], id, data);
                } else {
                    self.entities.remove(&[x, y, z]);
                }
            }
            self.changed.insert([x, y, z], state);
        }
    }

    fn set_block_entity(&mut self, pos: [i32; 3], id: &str, data: Compound) {
        self.entities.insert(pos, with_metadata(pos, id, data));
    }

    fn schedule_block_tick(&mut self, _: i32, _: i32, _: i32, _: patinamc_data::BlockId) {}

    fn schedule_fluid_tick(&mut self, _: i32, _: i32, _: i32, _: patinamc_data::FluidId) {}

    fn height(&self, heightmap: Heightmap, x: i32, z: i32) -> i32 {
        let counts = |state: BlockState| {
            let data = state.data();
            match heightmap.kept() {
                Heightmap::OceanFloor => data.is_ocean_floor(),
                Heightmap::MotionBlocking => data.is_motion_blocking(),
                Heightmap::MotionBlockingNoLeaves => data.is_motion_blocking_no_leaves(),
                _ => !data.is_air(),
            }
        };
        (-64..320)
            .rev()
            .find(|&y| counts(self.block(x, y, z)))
            .map_or(-64, |y| y + 1)
    }

    fn biome(&self, _: i32, _: i32, _: i32) -> u16 {
        self.biome
    }

    fn is_cold(&self, biome: u16, _: [i32; 3]) -> bool {
        // The freezing experiments use these cold biomes below the altitude correction.
        let registry = SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
        matches!(
            registry.entries[usize::from(biome)],
            "minecraft:snowy_plains" | "minecraft:frozen_river"
        )
    }

    fn sea_level(&self) -> i32 {
        63
    }

    fn biomes_near(&self, _: (i32, i32)) -> Vec<u16> {
        vec![self.biome]
    }
}

fn describe(state: BlockState) -> String {
    let mut out = state.block().name().to_owned();
    let properties: Vec<String> = state
        .properties()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    if !properties.is_empty() {
        out += &format!("[{}]", properties.join(","));
    }
    out
}

#[test]
fn waterlily_patch_stays_on_the_water() {
    let data = data::worldgen();
    let registries = Registries {
        features: &data["feature"],
        placed: &data["placed_feature"],
        providers: &data["block_state_provider"],
    };
    let patch = Placed::parse(&serde_json::json!("minecraft:patch_waterlily"), &registries);
    let ground = "bedrock,stone*124,mud*2,water*2";
    let biome = "minecraft:mangrove_swamp";
    let mut level = Layered::new(ground, biome);
    let mut random = FeatureRandom::new(6_947_845_299_269_018_909);
    assert!(patch.place(&mut level, &mut random, [0, -64, 0], &|_, _| true));
    let mut positions: Vec<_> = level.changed.into_keys().collect();
    positions.sort_unstable();
    // The probe's patch on the same layers and seed.
    assert_eq!(
        positions,
        [
            [0, 65, 3],
            [2, 65, -1],
            [3, 65, 1],
            [3, 65, 15],
            [4, 65, 10],
            [5, 65, 5],
            [6, 65, 14],
            [7, 65, -6],
            [7, 65, 7],
            [8, 65, 1],
            [10, 65, -4],
        ]
    );
}

#[test]
fn single_block_features_require_support() {
    // Support cases from `tools/feature-probe place`, before lighting.
    for (block, ground, placed) in [
        ("lily_pad", "water", true),
        ("lily_pad", "water[level=4]", false),
        ("lily_pad", "water[level=8]", false),
        ("lily_pad", "water*2", false),
        ("lily_pad", "oak_leaves[waterlogged=true]", true),
        ("lily_pad", "frosted_ice", true),
        ("brown_mushroom", "water", false),
        ("brown_mushroom", "mud", true),
        ("brown_mushroom", "glass", false),
        ("red_mushroom", "podzol", true),
        ("red_mushroom", "oak_slab[type=top]", false),
        ("leaf_litter", "oak_leaves", false),
        ("leaf_litter", "stone", true),
        ("seagrass", "air,water", false),
        ("seagrass", "ice,water", true),
        ("tall_seagrass", "stone,water*2", true),
        ("tall_seagrass", "stone,water,water[level=4]", false),
        ("tall_seagrass", "stone,water[level=4],water", false),
        ("tall_seagrass", "magma_block,water*2", false),
        ("sea_pickle", "oak_slab[type=bottom],water", false),
        ("sea_pickle", "stone,water", true),
        ("spore_blossom", "air*2,stone", true),
        ("spore_blossom", "air*2,oak_leaves", false),
        ("spore_blossom", "air,water,stone", false),
        ("spore_blossom", "air,lava,stone", true),
    ] {
        let configured = Feature::SimpleBlock(StateProvider::Simple(block.parse().unwrap()));
        let mut level = Layered::new(&format!("air*128,{ground}"), "minecraft:swamp");
        let mut random = FeatureRandom::new(1);
        let pos = [0, 65, 0];
        assert_eq!(
            configured.place(&mut level, &mut random, pos, &|_, _| false),
            placed,
            "{block} on {ground}"
        );
        assert_eq!(
            level.changed.contains_key(&pos),
            placed,
            "{block} on {ground}"
        );
        if block == "tall_seagrass" && placed {
            assert_eq!(level.block(0, 66, 0).get_str("half"), Some("upper"));
        }
    }
}

#[test]
fn trees_place_trunks_on_clear_ground() {
    let data = data::worldgen();
    let registries = Registries {
        features: &data["feature"],
        placed: &data["placed_feature"],
        providers: &data["block_state_provider"],
    };
    for (tree, log) in [
        ("acacia", "minecraft:acacia_log"),
        ("mega_spruce", "minecraft:spruce_log"),
        ("mega_jungle_tree", "minecraft:jungle_log"),
        ("cherry", "minecraft:cherry_log"),
        ("azalea_tree", "minecraft:oak_log"),
        ("mangrove", "minecraft:mangrove_log"),
        ("tall_mangrove", "minecraft:mangrove_log"),
    ] {
        let feature = Feature::parse(&serde_json::json!(format!("minecraft:{tree}")), &registries);
        let mut level = Layered::new("bedrock,stone*124,dirt*3,grass_block", "minecraft:plains");
        let mut random = FeatureRandom::new(1);
        assert!(
            feature.place(&mut level, &mut random, [0, 65, 0], &|_, _| false),
            "{tree}"
        );
        assert!(
            level
                .changed
                .values()
                .any(|state| state.block().name() == log),
            "{tree}"
        );
    }
}

#[derive(Default)]
struct Trial {
    blocks: BTreeMap<[i32; 3], String>,
    next_random: Option<i64>,
    entities: BTreeMap<[i32; 3], Compound>,
}

/// Runs every experiment of every dump and lists those whose blocks differ.
#[test]
fn places_match_vanilla() {
    let Ok(dir) = std::env::var("PATINAMC_FEATURE_PROBE") else {
        return;
    };
    let dumps = std::path::Path::new(&dir).join("places");
    let experiments = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/feature-probe/places"
    );
    let data = data::worldgen();
    let registries = Registries {
        features: &data["feature"],
        placed: &data["placed_feature"],
        providers: &data["block_state_provider"],
    };
    let mut checked = 0;
    let mut wrong = Vec::new();
    let mut names: Vec<_> = std::fs::read_dir(experiments)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    names.sort();
    let only = std::env::var_os("PATINAMC_FEATURE_PROBE_CASE");
    for input in names
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "txt"))
        .filter(|p| only.as_ref().is_none_or(|case| p.file_stem() == Some(case)))
    {
        let dump = dumps.join(input.with_extension("out").file_name().unwrap());
        let output = match std::fs::read_to_string(&dump) {
            Ok(output) => output,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => panic!("read {}: {error}", dump.display()),
        };
        // The probe's output by run name, in order: experiments on different
        // terrain share names.
        let mut runs: HashMap<String, VecDeque<Trial>> = HashMap::new();
        let mut current = None;
        for line in output.lines() {
            if let Some(rest) = line.strip_prefix("experiment ") {
                runs.entry(rest.to_owned())
                    .or_default()
                    .push_back(Trial::default());
                current = Some(rest.to_owned());
            } else if let Some(rest) = line.strip_prefix("final ")
                && let Some(finals) = current
                    .as_ref()
                    .and_then(|name| runs.get_mut(name)?.back_mut())
            {
                let fields: Vec<&str> = rest.splitn(4, ' ').collect();
                let pos = std::array::from_fn(|i| fields[i].parse().unwrap());
                finals.blocks.insert(pos, fields[3].to_owned());
            } else if let Some(rest) = line.strip_prefix("block entity ")
                && let Some(trial) = current
                    .as_ref()
                    .and_then(|name| runs.get_mut(name)?.back_mut())
            {
                let fields: Vec<_> = rest.splitn(4, ' ').collect();
                let pos = std::array::from_fn(|i| fields[i].parse().unwrap());
                let bytes = fields[3]
                    .as_bytes()
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                    .collect::<Vec<_>>();
                trial.entities.insert(
                    pos,
                    read_disk_compound(bytes.as_slice(), Limits::unlimited()).unwrap(),
                );
            } else if let Some(value) = line.strip_prefix("next random ")
                && let Some(trial) = current
                    .as_ref()
                    .and_then(|name| runs.get_mut(name)?.back_mut())
            {
                trial.next_random = Some(value.parse().unwrap());
            }
        }
        for line in std::fs::read_to_string(input).unwrap().lines() {
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let fields: Vec<&str> = line.splitn(5, '|').map(str::trim).collect();
            let seeds: Vec<i64> = fields[1].split("..").map(|s| s.parse().unwrap()).collect();
            let at: Vec<i32> = fields[2].split(' ').map(|s| s.parse().unwrap()).collect();
            let json = if fields[4].starts_with('{') {
                serde_json::from_str(fields[4]).unwrap()
            } else {
                Value::String(fields[4].to_owned())
            };
            let placed = Placed::parse(&json, &registries);
            for seed in seeds[0]..=*seeds.last().unwrap() {
                let name = format!("{} seed {seed}", fields[4]);
                let trial = runs
                    .get_mut(&name)
                    .and_then(VecDeque::pop_front)
                    .unwrap_or_else(|| panic!("{} has no run {name}", dump.display()));
                let mut level = Layered::new(fields[0], fields[3]);
                let mut random = FeatureRandom::new(seed);
                // A registered placed feature passes the biome filter where
                // the biome lists it, as decoration checks; an inline one never.
                let listed = fields[4].starts_with("minecraft:")
                    && data["biome"][fields[3]]["features"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .flat_map(|step| step.as_array().unwrap())
                        .any(|f| f == fields[4]);
                placed.place(&mut level, &mut random, [at[0], at[1], at[2]], &|_, _| {
                    listed
                });
                let next_mismatch = trial.next_random.and_then(|expected| {
                    let actual = random.next_i64();
                    (actual != expected).then_some((actual, expected))
                });
                let theirs = trial.blocks;
                let ours: BTreeMap<[i32; 3], String> = level
                    .changed
                    .iter()
                    .filter(|(pos, state)| **state != level.layer(pos[1]))
                    .map(|(pos, state)| (*pos, describe(*state)))
                    .collect();
                checked += 1;
                let entities_differ = level.entities != trial.entities;
                if ours != theirs || next_mismatch.is_some() || entities_differ {
                    if entities_differ {
                        eprintln!(
                            "{name}: block entities differ\nPatinaMC: {:?}\nVanilla: {:?}",
                            level.entities, trial.entities
                        );
                    }
                    if std::env::var_os("PATINAMC_PROBE_VERBOSE").is_some() {
                        eprintln!("{name}");
                        for (pos, state) in &theirs {
                            if ours.get(pos) != Some(state) {
                                eprintln!("  {pos:?} theirs {state} ours {:?}", ours.get(pos));
                            }
                        }
                        for (pos, state) in &ours {
                            if !theirs.contains_key(pos) {
                                eprintln!("  {pos:?} theirs none ours {state}");
                            }
                        }
                    }
                    let missing = theirs
                        .iter()
                        .filter(|(p, s)| ours.get(*p) != Some(s))
                        .count();
                    let extra = ours
                        .iter()
                        .filter(|(p, s)| theirs.get(*p) != Some(s))
                        .count();
                    wrong.push(format!(
                        "{}: {} blocks, {missing} missing, {extra} extra; first theirs {:?} ours {:?}; next random mismatch (ours, vanilla) {next_mismatch:?}",
                        &name[..name.len().min(150)],
                        theirs.len(),
                        theirs.iter().find(|(p, s)| ours.get(*p) != Some(s)),
                        ours.iter().find(|(p, s)| theirs.get(*p) != Some(s)),
                    ));
                }
            }
        }
    }
    for line in &wrong {
        eprintln!("{line}");
    }
    eprintln!("{checked} runs, {} differ", wrong.len());
    assert!(checked > 0, "no placement experiments matched");
    assert!(wrong.is_empty());
}
