//! Replays the probe's `places` experiments: each placed feature runs on
//! the same layered terrain with the same seed, and must leave exactly the
//! blocks vanilla left. The experiments are `tools/feature-probe/places/*.txt`;
//! the probe's output for `<name>.txt` is `$GLOWBERRY_FEATURE_PROBE/places/<name>.out`.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    sync::LazyLock,
};

use glowberry_data::{BlockId, BlockState, FluidId, SyncedRegistry};
use glowberry_nbt::{Compound, Limits, read_disk_compound};
use serde_json::Value;

use crate::{
    Worldgen,
    block_entity::{default_data, with_metadata},
    carving::Carvers,
    decoration::{FeatureWorld, Features, Heightmap},
    feature::{Feature, Placed},
    provider::StateProvider,
    random::FeatureRandom,
    value::{Bounds, OVERWORLD},
};

static WORLDGEN: LazyLock<Worldgen> = LazyLock::new(Worldgen::load);

/// Layers of blocks from the bottom of the world, the same in every column
/// but for boxes of columns with layers of their own, as the probe's fake
/// level reads them: `layers / x1..x2 z1..z2 : layers`. A later box wins.
struct Layered {
    layers: Vec<BlockState>,
    boxes: Vec<([i32; 4], Vec<BlockState>)>,
    changed: HashMap<[i32; 3], BlockState>,
    entities: BTreeMap<[i32; 3], Compound>,
    crystals: Vec<[f64; 3]>,
    /// Where a fluid tick was scheduled.
    fluid_ticks: BTreeSet<[i32; 3]>,
    block_ticks: Vec<[i32; 3]>,
    post_processing: Vec<[i32; 3]>,
    biome: u16,
    brightness: u8,
    /// The generator's sea level and the heights it fills. The probe's
    /// level keeps the overworld's height under either generator.
    sea_level: i32,
    generation: Bounds,
}

impl Layered {
    fn new(spec: &str, biome: &str) -> Self {
        let layers = |spec: &str| {
            let mut layers = Vec::new();
            for layer in spec.trim().split(',') {
                let (name, count) = layer.split_once('*').unwrap_or((layer, "1"));
                let state: BlockState = name
                    .trim()
                    .parse()
                    .unwrap_or_else(|_| panic!("block {name}"));
                layers.extend(std::iter::repeat_n(state, count.parse().unwrap()));
            }
            layers
        };
        let mut columns = spec.split('/');
        let base = layers(columns.next().unwrap());
        let boxes = columns
            .map(|column| {
                let (spans, spec) = column.split_once(':').expect("a box and its layers");
                let mut ends = spans
                    .split_whitespace()
                    .flat_map(|span| span.split(".."))
                    .map(|end| end.parse().unwrap());
                (std::array::from_fn(|_| ends.next().unwrap()), layers(spec))
            })
            .collect();
        let biomes = SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
        Self {
            layers: base,
            boxes,
            changed: HashMap::new(),
            entities: BTreeMap::new(),
            crystals: Vec::new(),
            fluid_ticks: BTreeSet::new(),
            block_ticks: Vec::new(),
            post_processing: Vec::new(),
            biome: biomes.id_of(biome).unwrap() as u16,
            brightness: 0,
            sea_level: 63,
            generation: OVERWORLD,
        }
    }

    /// The block the terrain has at a position before anything is placed.
    fn layer(&self, [x, y, z]: [i32; 3]) -> BlockState {
        let column = self
            .boxes
            .iter()
            .rfind(|([x1, x2, z1, z2], _)| (*x1..=*x2).contains(&x) && (*z1..=*z2).contains(&z))
            .map_or(&self.layers, |(_, layers)| layers);
        usize::try_from(y + 64)
            .ok()
            .and_then(|i| column.get(i).copied())
            .unwrap_or(glowberry_data::block::AIR)
    }
}

impl FeatureWorld for Layered {
    fn with_level_random<T>(
        &mut self,
        draw: impl FnOnce(&mut dyn glowberry_terrain::random::Rng) -> T,
    ) -> T {
        // FeatureProbe supplies a fresh source for each level request.
        draw(&mut glowberry_terrain::random::Legacy::new(0))
    }

    fn block(&self, x: i32, y: i32, z: i32) -> BlockState {
        self.changed
            .get(&[x, y, z])
            .copied()
            .unwrap_or_else(|| self.layer([x, y, z]))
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

    fn spawn_crystal(&mut self, pos: [f64; 3], _: f32) {
        self.crystals.push(pos);
    }

    fn schedule_block_tick(&mut self, x: i32, y: i32, z: i32, _: BlockId) {
        self.block_ticks.push([x, y, z]);
    }

    fn schedule_fluid_tick(&mut self, x: i32, y: i32, z: i32, _: FluidId) {
        self.fluid_ticks.insert([x, y, z]);
    }

    fn mark_post_processing(&mut self, x: i32, y: i32, z: i32) {
        self.post_processing.push([x, y, z]);
    }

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

    fn light_level(&self, _: [i32; 3]) -> u8 {
        self.brightness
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
        self.sea_level
    }

    fn generation(&self) -> Bounds {
        self.generation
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
    let registries = WORLDGEN.registries();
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
fn sugar_cane_requires_a_supported_bank() {
    let registries = WORLDGEN.registries();
    let cane = Placed::parse(
        &serde_json::json!({
            "feature": "minecraft:sugar_cane",
            "placement": [{
                "type": "minecraft:block_predicate_filter",
                "predicate": {"type": "minecraft:would_survive", "state": "minecraft:sugar_cane"}
            }]
        }),
        &registries,
    );
    // Outcomes from the probe's would_survive filter on the same columns.
    for (ground, side, grows) in [
        ("grass_block", "water", true),
        ("sand", "water", true),
        ("snow_block", "water", false),
        ("stone", "water", false),
        ("gravel", "water", false),
        ("grass_block", "ice", false),
        ("grass_block", "frosted_ice", true),
        ("grass_block", "air", false),
        ("water", "water", false),
        ("grass_block", "oak_slab[waterlogged=true]", true),
    ] {
        let terrain = format!("bedrock,stone*125,{side} / 0..0 0..0 : bedrock,stone*125,{ground}");
        let mut level = Layered::new(&terrain, "minecraft:ice_spikes");
        let mut random = FeatureRandom::new(4);
        assert_eq!(
            cane.place(&mut level, &mut random, [0, 63, 0], &|_, _| true),
            grows,
            "{ground} beside {side}"
        );
        assert_eq!(level.changed.len(), if grows { 2 } else { 0 });
    }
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
        ("brown_mushroom", "glass", true),
        ("red_mushroom", "podzol", true),
        ("red_mushroom", "oak_slab[type=top]", true),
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
        let configured = Feature::SimpleBlock {
            provider: StateProvider::Simple(block.parse().unwrap()),
            schedule_tick: false,
        };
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
fn pale_carpet_climbs_individual_sides_without_spending_feature_draws() {
    let mut level = Layered::new("bedrock,stone*63", "minecraft:pale_garden");
    for (x, z) in [(0, -1), (1, 0), (0, 1), (-1, 0)] {
        for y in 0..=1 {
            level.set_block(x, y, z, glowberry_data::block::STONE);
        }
    }
    let carpet = Feature::SimpleBlock {
        provider: StateProvider::Simple(glowberry_data::block::PALE_MOSS_CARPET),
        schedule_tick: false,
    };
    let mut random = FeatureRandom::new(1);
    assert!(carpet.place(&mut level, &mut random, [0, 0, 0], &|_, _| true));
    for side in ["north", "east", "south", "west"] {
        let (base, top) = if side == "south" {
            ("low", "none")
        } else {
            ("tall", "low")
        };
        assert_eq!(level.block(0, 0, 0).get_str(side), Some(base));
        assert_eq!(level.block(0, 1, 0).get_str(side), Some(top));
    }
    assert_eq!(random.next_i64(), -1_033_667_707_451_936_253);
}

#[test]
fn small_mushrooms_survive_on_sturdy_ground_in_bright_light() {
    for block in ["brown_mushroom", "red_mushroom"] {
        let mushroom = Feature::SimpleBlock {
            provider: StateProvider::Simple(block.parse().unwrap()),
            schedule_tick: false,
        };
        for (ground, brightness, grows) in [
            ("grass_block", 12, true),
            ("grass_block", 13, true),
            ("snow_block", 15, true),
            ("podzol", 15, true),
            ("mycelium", 15, true),
        ] {
            let terrain = format!("bedrock,stone*125,{ground}");
            let mut level = Layered::new(&terrain, "minecraft:ice_spikes");
            level.brightness = brightness;
            let mut random = FeatureRandom::new(4);
            assert_eq!(
                mushroom.place(&mut level, &mut random, [0, 63, 0], &|_, _| true),
                grows,
                "{block} on {ground} at brightness {brightness}"
            );
        }
    }
}

#[test]
fn overlapping_spruces_skip_the_leaf_supported_by_its_neighbour() {
    let spruce = configured_feature("minecraft:spruce");
    let mut level = Layered::new("bedrock,stone*124,dirt*3,grass_block", "minecraft:plains");
    let mut random = FeatureRandom::new(1);
    spruce.place(&mut level, &mut random, [0, 65, 0], &|_, _| false);
    level.block_ticks.clear();
    spruce.place(&mut level, &mut random, [3, 65, 1], &|_, _| false);

    // The new leaf at z=0 is three steps from a log via the old leaf at -1.
    // Only the old leaf asks for a check when the two meet.
    assert_eq!(
        &level.block_ticks[6..9],
        &[[1, 67, -1], [1, 67, 2], [1, 69, 0]]
    );
}

/// A supported fallen-log mushroom survives the neighbouring canopy's shape update.
#[test]
fn tree_edge_refresh_keeps_a_supported_mushroom_beside_leaf_litter() {
    let fallen = configured_feature("minecraft:fallen_oak_tree");
    let oak = configured_feature("minecraft:oak_leaf_litter");
    for brightness in [0, 15] {
        let mut level = Layered::new("bedrock,stone*124,dirt*3,grass_block", "minecraft:forest");
        level.brightness = brightness;
        let mut random = FeatureRandom::new(3);
        fallen.place(&mut level, &mut random, [0, 65, 0], &|_, _| false);
        assert_eq!(
            level.block(0, 66, -3).block().name(),
            "minecraft:red_mushroom"
        );
        oak.place(&mut level, &mut random, [2, 65, 0], &|_, _| false);
        assert_eq!(
            level.block(0, 66, -3).block().name(),
            "minecraft:red_mushroom",
            "red_mushroom at brightness {brightness}"
        );
    }
}

fn configured_feature(feature: &str) -> Feature {
    let registries = WORLDGEN.registries();
    Feature::parse(&serde_json::json!(feature), &registries)
}

/// The blocks named `block` that a registered feature leaves on `terrain`,
/// placed at `origin` with the probe's seeding, in order of position.
fn placed_blocks(
    terrain: &str,
    feature: &str,
    seed: i64,
    origin: [i32; 3],
    block: &str,
) -> Vec<([i32; 3], BlockState)> {
    let feature = configured_feature(feature);
    let mut level = Layered::new(terrain, "minecraft:forest");
    let mut random = FeatureRandom::new(seed);
    feature.place(&mut level, &mut random, origin, &|_, _| false);
    let mut found: Vec<_> = level
        .changed
        .iter()
        .filter(|(_, state)| state.block().name() == block)
        .map(|(pos, state)| (*pos, *state))
        .collect();
    found.sort_by_key(|(pos, _)| *pos);
    found
}

#[test]
fn pale_carpet_climbs_two_layers_of_leaves() {
    use glowberry_data::block::PALE_MOSS_CARPET;

    let mut level = Layered::new(
        "bedrock,stone*63 / 1..1 0..0 : bedrock,stone*63,oak_leaves*2",
        "minecraft:pale_garden",
    );
    let carpet = Feature::SimpleBlock {
        provider: StateProvider::Simple(PALE_MOSS_CARPET),
        schedule_tick: false,
    };
    assert!(carpet.place(
        &mut level,
        &mut FeatureRandom::new(1),
        [0, 0, 0],
        &|_, _| true
    ));
    assert_eq!(level.block(0, 0, 0).get_str("east"), Some("tall"));
    assert_eq!(level.block(0, 1, 0).get_str("east"), Some("low"));
}

#[test]
fn tree_growing_beside_pale_carpet_adds_a_low_side() {
    let carpet = placed_blocks(
        "bedrock,stone*124,dirt*3,grass_block / 1..1 0..0 : bedrock,stone*124,dirt*3,grass_block,pale_moss_carpet",
        "minecraft:oak",
        1,
        [0, 65, 0],
        "minecraft:pale_moss_carpet",
    );
    assert_eq!(
        carpet,
        [(
            [1, 65, 0],
            glowberry_data::block::PALE_MOSS_CARPET
                .with_str("west", "low")
                .unwrap()
        )]
    );
}

#[test]
fn sculk_vein_spreads_around_a_corner_instead_of_onto_sculk() {
    for support in ["sculk", "sculk_catalyst", "deepslate"] {
        let plot =
            format!("air / -1..-1 0..0 : air*64,deepslate / -1..-1 -1..-1 : air*64,{support}");
        let faces = placed_blocks(
            &plot,
            "minecraft:sculk_vein",
            5,
            [0, 0, 0],
            "minecraft:sculk_vein",
        );
        let (pos, face) = if support == "deepslate" {
            ([0, 0, -1], "west")
        } else {
            ([-1, 1, 0], "down")
        };
        assert_eq!(faces.len(), 2);
        assert!(
            faces
                .iter()
                .any(|&(at, state)| at == pos && state.get_str(face) == Some("true"))
        );
    }
}

const FOREST_FLOOR: &str = "bedrock,stone*124,dirt*3,grass_block";

/// A dry chunk at (0, 0), where local and world coordinates coincide.
impl crate::carving::Carvable for Layered {
    fn block(&self, x: i32, y: i32, z: i32) -> u16 {
        FeatureWorld::block(self, x, y, z).0
    }

    fn set_block(&mut self, x: i32, y: i32, z: i32, state: u16) {
        FeatureWorld::set_block(self, x, y, z, BlockState(state));
    }

    fn opened(&mut self, _: i32, _: i32, _: i32) -> Option<u16> {
        Some(glowberry_data::block::AIR.0)
    }

    fn floor_material(&mut self, _: [i32; 3], _: Option<i32>, _: i32) -> Option<u16> {
        None
    }
}

#[test]
fn shared_worldgen_preserves_carving_decoration_and_structure_features() {
    let data = Worldgen::load();
    let overworld = (data.overworld_carvers(), data.overworld_features(42));
    let nether = (data.nether_carvers(), data.nether_features(42));
    let trees = data.structure_features(["minecraft:oak"]);
    drop(data);

    let generate = |mut level: Layered, (carvers, features): (Carvers, Features)| {
        carvers.carve(42, (0, 0), level.generation, &mut level);
        assert!(!level.changed.is_empty());
        let carved = level.changed.len();
        features.decorate((0, 0), &mut level);
        assert!(level.changed.len() > carved);
        level.changed
    };
    let plains = || Layered::new(FOREST_FLOOR, "minecraft:plains");
    let wastes = || {
        let mut level = Layered::new("air*64,netherrack*128", "minecraft:nether_wastes");
        level.generation = Bounds {
            min_y: 0,
            max_y: 127,
        };
        level.sea_level = 32;
        level
    };
    assert_eq!(
        generate(plains(), overworld),
        generate(plains(), (Carvers::overworld(), Features::overworld(42)))
    );
    assert_eq!(
        generate(wastes(), nether),
        generate(wastes(), (Carvers::nether(), Features::nether(42)))
    );
    let mut level = plains();
    let mut random = FeatureRandom::new(1);
    assert!(
        trees[0]
            .1
            .place(&mut level, &mut random, [0, 65, 0], &|_, _| false)
    );
    assert_eq!(level.block(0, 65, 0).block().name(), "minecraft:oak_log");
}

#[test]
fn leaf_litter_uses_the_trunk_footprint_on_a_slope() {
    let raised = "bedrock,stone*124,dirt*4,grass_block";
    let both = format!("{FOREST_FLOOR} / 1..1 0..1 : {raised} / 0..0 1..1 : {raised}");
    let east = format!("{FOREST_FLOOR} / 1..1 0..1 : {raised}");
    let south = format!("{FOREST_FLOOR} / 0..1 1..1 : {raised}");
    for (terrain, count, pos) in [
        (both, 17, [2, 65, -4]),
        (east, 21, [2, 65, -2]),
        (south, 23, [-1, 65, -4]),
    ] {
        let litter = placed_blocks(
            &terrain,
            "minecraft:dark_oak_leaf_litter",
            0,
            [0, 65, 0],
            "minecraft:leaf_litter",
        );
        assert_eq!(litter.len(), count);
        let state = "minecraft:leaf_litter[facing=north,segment_amount=2]"
            .parse()
            .unwrap();
        assert!(litter.contains(&(pos, state)));
    }
}

#[test]
fn leaf_litter_uses_the_lowest_write_above_existing_soil() {
    let terrain = format!("{FOREST_FLOOR} / 0..0 0..0 : bedrock,stone*124,dirt*4");
    let litter = placed_blocks(
        &terrain,
        "minecraft:red_poplar_leaf_litter",
        1,
        [0, 65, 0],
        "minecraft:leaf_litter",
    );
    assert_eq!(litter.len(), 24);
    let state = "minecraft:leaf_litter[facing=north,segment_amount=1]"
        .parse()
        .unwrap();
    assert!(litter.contains(&([-2, 65, -3], state)));
}

#[test]
fn glow_lichen_shuffles_wall_attachments_clockwise() {
    // The placement probe leaves one lichen attached to the south and west
    // walls, after trying the available walls in its shuffled order.
    let terrain = "air*70 / -3..-1 -3..3 : stone*82 / 2..3 -3..3 : tuff*82 \
                   / 0..1 -3..-1 : deepslate*82 / 0..1 1..3 : calcite*82";
    assert_eq!(
        placed_blocks(
            terrain,
            "minecraft:glow_lichen",
            2,
            [0, 9, 0],
            "minecraft:glow_lichen"
        ),
        vec![(
            [0, 9, 0],
            "minecraft:glow_lichen[south=true,west=true]"
                .parse()
                .unwrap()
        )]
    );
}

#[test]
fn ice_patch_marks_only_two_blocks_above_each_columns_highest_write() {
    let feature = configured_feature("minecraft:ice_patch");
    for (upper, marked) in [("short_grass", 2), ("air", 1)] {
        let terrain = format!("bedrock,stone*124,dirt*3,snow_block,snow,{upper},gravel");
        let mut level = Layered::new(&terrain, "minecraft:ice_spikes");
        feature.place(
            &mut level,
            &mut FeatureRandom::new(0),
            [0, 64, 0],
            &|_, _| false,
        );
        assert_eq!(level.post_processing.len(), 13 * marked);
        let centre: Vec<_> = level
            .post_processing
            .iter()
            .filter(|p| p[0] == 0 && p[2] == 0)
            .copied()
            .collect();
        assert_eq!(centre, [[0, 65, 0], [0, 66, 0]][..marked]);
    }
}

#[test]
fn lava_lake_marks_blocks_above_the_cavity_and_lining() {
    let mut level = Layered::new("bedrock,stone*125", "minecraft:plains");
    assert!(configured_feature("minecraft:lake_lava").place(
        &mut level,
        &mut FeatureRandom::new(2),
        [0, 55, 0],
        &|_, _| true,
    ));
    assert_eq!(level.post_processing.len(), 789);
    assert_eq!(
        level
            .post_processing
            .iter()
            .filter(|&&pos| pos == [-6, 57, -5])
            .count(),
        2
    );
}

#[test]
fn sand_disk_marks_again_below_a_gap_in_its_writes() {
    let terrain = "bedrock,stone*122,dirt,stone,dirt,stone*3";
    let mut level = Layered::new(terrain, "minecraft:river");
    assert!(configured_feature("minecraft:disk_sand").place(
        &mut level,
        &mut FeatureRandom::new(2),
        [0, 60, 0],
        &|_, _| true,
    ));
    let centre: Vec<_> = level
        .post_processing
        .iter()
        .filter_map(|&[x, y, z]| (x == 0 && z == 0).then_some(y))
        .collect();
    assert_eq!(centre, [62, 63, 60, 61]);
}

/// Vanilla's fallen poplar for seed 2 lies along x from 90 to 93. Its logs
/// try north then south without drawing a starting side, and the log at 92
/// loses its south side to the mushroom beside it.
#[test]
fn fallen_logs_grow_shelf_mushrooms_across_their_axis() {
    let shelves = placed_blocks(
        FOREST_FLOOR,
        "minecraft:fallen_poplar_tree",
        2,
        [88, 65, 4001],
        "minecraft:shelf_mushroom",
    );
    let vanilla = [
        ([90, 65, 4000], "0", "north"),
        ([91, 65, 4002], "0", "south"),
        ([93, 65, 4000], "1", "north"),
    ];
    let shelves: Vec<_> = shelves
        .iter()
        .map(|(pos, state)| {
            (
                *pos,
                state.get_str("age").unwrap(),
                state.get_str("facing").unwrap(),
            )
        })
        .collect();
    assert_eq!(shelves, vanilla);
}

/// The same tree with water two blocks either side of where it falls:
/// vanilla places no shelf mushroom, since every spot has water beside it.
#[test]
fn shelf_mushrooms_avoid_water() {
    let pond = format!("{FOREST_FLOOR},water");
    let terrain = format!(
        "{FOREST_FLOOR} / 2..12 2..12 : {pond} / -12..-2 2..12 : {pond} \
         / 2..12 -12..-2 : {pond} / -12..-2 -12..-2 : {pond}"
    );
    for seed in 1..=6 {
        let shelves = placed_blocks(
            &terrain,
            "minecraft:fallen_poplar_tree",
            seed,
            [0, 65, 0],
            "minecraft:shelf_mushroom",
        );
        assert!(shelves.is_empty(), "seed {seed}: {shelves:?}");
    }
    let dry = placed_blocks(
        FOREST_FLOOR,
        "minecraft:fallen_poplar_tree",
        2,
        [0, 65, 0],
        "minecraft:shelf_mushroom",
    );
    assert_eq!(dry.len(), 3);
}

#[test]
fn shelf_mushrooms_replace_leaf_litter_but_not_water() {
    for (cover, placed) in [("leaf_litter", true), ("water", false)] {
        let terrain = format!("{FOREST_FLOOR} / 90..90 4000..4000 : {FOREST_FLOOR},{cover}");
        let shelves = placed_blocks(
            &terrain,
            "minecraft:fallen_poplar_tree",
            2,
            [88, 65, 4001],
            "minecraft:shelf_mushroom",
        );
        assert_eq!(
            shelves.iter().any(|(pos, _)| *pos == [90, 65, 4000]),
            placed
        );
    }
}

/// Stone ores replace one another, so the ore placed last owns the overlap.
/// Vanilla does the same, which is why andesite, diorite and granite swap
/// with the order neighbouring chunks are decorated in.
#[test]
fn a_later_stone_ore_replaces_an_earlier_one() {
    let registries = WORLDGEN.registries();
    // Each vein keeps its own seed, so it has the same shape alone and after
    // the other.
    let place = |veins: &[(&str, i64)]| {
        let mut level = Layered::new("bedrock,deepslate*60,stone*140", "minecraft:plains");
        for &(name, seed) in veins {
            let ore = Feature::parse(&serde_json::json!(name), &registries);
            let mut random = FeatureRandom::new(seed);
            ore.place(&mut level, &mut random, [0, 20, 0], &|_, _| false);
        }
        level.changed
    };
    let granite = place(&[("minecraft:ore_granite", 1)]);
    let andesite = place(&[("minecraft:ore_andesite", 2)]);
    let both = place(&[("minecraft:ore_granite", 1), ("minecraft:ore_andesite", 2)]);
    assert!(andesite.keys().any(|pos| granite.contains_key(pos)));
    assert!(granite.keys().any(|pos| !andesite.contains_key(pos)));
    for (pos, state) in &both {
        let wanted = if andesite.contains_key(pos) {
            "minecraft:andesite"
        } else {
            "minecraft:granite"
        };
        assert_eq!(state.block().name(), wanted, "{pos:?}");
    }
    assert_eq!(
        both.len(),
        granite.len()
            + andesite
                .keys()
                .filter(|pos| !granite.contains_key(*pos))
                .count()
    );
}

#[test]
fn trees_place_trunks_on_clear_ground() {
    let registries = WORLDGEN.registries();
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

/// How many of each block a placement left, and the box they lie in.
fn census(level: &Layered) -> (BTreeMap<String, usize>, [[i32; 3]; 2]) {
    let mut counts = BTreeMap::new();
    let mut bounds = [[i32::MAX; 3], [i32::MIN; 3]];
    for (pos, state) in &level.changed {
        if *state == level.layer(*pos) {
            continue;
        }
        *counts.entry(describe(*state)).or_default() += 1;
        for axis in 0..3 {
            bounds[0][axis] = bounds[0][axis].min(pos[axis]);
            bounds[1][axis] = bounds[1][axis].max(pos[axis]);
        }
    }
    (counts, bounds)
}

/// The probe's fossils on the same layers and seed: the same bones under
/// coal, and under diamond ore lower down.
#[test]
fn fossils_bury_bones_under_ore() {
    let registries = WORLDGEN.registries();
    let ground = "bedrock,stone*124,dirt*3,grass_block";
    for (fossil, ore, at, bounds) in [
        (
            "fossil_coal",
            "coal_ore",
            [0, 20, 0],
            [[-6, -1, -3], [6, 2, 3]],
        ),
        (
            "fossil_diamonds",
            "deepslate_diamond_ore",
            [5, -20, 9],
            [[-1, -41, 6], [11, -38, 12]],
        ),
    ] {
        let feature = Feature::parse(
            &serde_json::json!(format!("minecraft:{fossil}")),
            &registries,
        );
        let mut level = Layered::new(ground, "minecraft:desert");
        let mut random = FeatureRandom::new(1);
        assert!(feature.place(&mut level, &mut random, at, &|_, _| false));
        let expected = [
            ("minecraft:bone_block[axis=x]".to_owned(), 11),
            ("minecraft:bone_block[axis=y]".to_owned(), 28),
            ("minecraft:bone_block[axis=z]".to_owned(), 38),
            (format!("minecraft:{ore}"), 19),
        ];
        assert_eq!(
            census(&level),
            (BTreeMap::from(expected), bounds),
            "{fossil}"
        );
    }
}

/// A fossil through a layer of water ticks every source beside its blocks,
/// as the probe's does: 90 of them, all in the two layers of water.
#[test]
fn fossils_wake_the_water_beside_them() {
    let registries = WORLDGEN.registries();
    let feature = Feature::parse(&serde_json::json!("minecraft:fossil_coal"), &registries);
    let mut level = Layered::new("bedrock,stone*61,water*2,stone*60", "minecraft:desert");
    let mut random = FeatureRandom::new(1);
    assert!(feature.place(&mut level, &mut random, [0, 20, 0], &|_, _| false));
    assert_eq!(level.fluid_ticks.len(), 90);
    assert!(
        level
            .fluid_ticks
            .iter()
            .all(|[_, y, _]| (-2..=-1).contains(y))
    );
}

/// The probe's icebergs on the same sea and seeds: an oval one capped with
/// snow, the same in blue ice from the bottom of the world, and a bare spire.
#[test]
fn icebergs_float_at_sea_level() {
    let registries = WORLDGEN.registries();
    let sea = "bedrock,stone*100,gravel*3,water*23";
    for (iceberg, seed, at, blocks, bounds) in [
        (
            "iceberg_packed",
            1,
            [0, 63, 0],
            &[("packed_ice", 1056), ("snow_block", 425)][..],
            [[-9, 52, -7], [9, 69, 7]],
        ),
        (
            "iceberg_blue",
            1,
            [7, -64, -3],
            &[("blue_ice", 1056), ("snow_block", 425)][..],
            [[-2, 52, -10], [16, 69, 4]],
        ),
        (
            "iceberg_packed",
            2,
            [0, 63, 0],
            &[("packed_ice", 1754)][..],
            [[-5, 46, -5], [5, 83, 5]],
        ),
    ] {
        let feature = Feature::parse(
            &serde_json::json!(format!("minecraft:{iceberg}")),
            &registries,
        );
        let mut level = Layered::new(sea, "minecraft:frozen_ocean");
        let mut random = FeatureRandom::new(seed);
        assert!(feature.place(&mut level, &mut random, at, &|_, _| false));
        let expected = blocks
            .iter()
            .map(|(name, count)| (format!("minecraft:{name}"), *count))
            .collect();
        assert_eq!(census(&level), (expected, bounds), "{iceberg} seed {seed}");
    }
}

/// The probe's ice spikes on the same snow and seeds: a thin one, a wide
/// one and one lifted into a tall spire, each on a pillar down to the stone.
#[test]
fn ice_spikes_stand_on_pillars() {
    let registries = WORLDGEN.registries();
    let feature = Feature::parse(&serde_json::json!("minecraft:ice_spike"), &registries);
    for (seed, ice, bounds) in [
        (257, 14, [[0, 61, -1], [1, 70, 1]]),
        (1, 197, [[-3, 61, -3], [3, 74, 3]]),
        (109, 485, [[-3, 61, -3], [3, 113, 3]]),
    ] {
        let mut level = Layered::new(
            "bedrock,stone*124,dirt*3,snow_block",
            "minecraft:ice_spikes",
        );
        let mut random = FeatureRandom::new(seed);
        assert!(feature.place(&mut level, &mut random, [0, 65, 0], &|_, _| false));
        let expected = BTreeMap::from([("minecraft:packed_ice".to_owned(), ice)]);
        assert_eq!(census(&level), (expected, bounds), "seed {seed}");
    }
    // Nothing on grass, and no draws spent finding that out.
    let mut level = Layered::new("bedrock,stone*124,dirt*3,grass_block", "minecraft:plains");
    let mut random = FeatureRandom::new(1);
    assert!(!feature.place(&mut level, &mut random, [0, 65, 0], &|_, _| false));
    assert!(level.changed.is_empty());
    assert_eq!(random.next_i64(), FeatureRandom::new(1).next_i64());
}

#[test]
fn ore_columns_match_individual_writes_and_air_exposure_draws() {
    for name in ["minecraft:ore_granite", "minecraft:ore_diamond_large"] {
        let Feature::Ore(ore) = configured_feature(name) else {
            unreachable!()
        };
        for seed in 0..96 {
            let at = [-17, [-64, -1, 0, 15, 16, 319][seed as usize % 6], 15];
            let mut fast = Layered::new("stone*65,air,stone*318", "minecraft:plains");
            let mut slow = Layered::new("stone*65,air,stone*318", "minecraft:plains");
            let mut a = FeatureRandom::new(seed);
            let mut b = FeatureRandom::new(seed);
            assert_eq!(
                ore.place::<true>(&mut fast, &mut a, at),
                ore.place::<false>(&mut slow, &mut b, at)
            );
            assert_eq!(fast.changed, slow.changed, "{name}, seed {seed}");
            assert_eq!(a.next_i64(), b.next_i64());
        }
    }
}

#[test]
fn geode_pruning_preserves_the_shell_and_following_draws() {
    let registries = WORLDGEN.registries();
    let mut config = registries.features["minecraft:amethyst_geode"].clone();
    // A fixed centre and spread put a point seven blocks away on the
    // outer shell when 1 / sqrt(50) * 3 equals the layer threshold.
    for seed in 0..20 {
        if seed >= 10 {
            config["outer_wall_distance"] = 5.into();
            config["distribution_points"] = 3.into();
            config["point_offset"] = 1.into();
            config["noise_multiplier"] = 0.0.into();
            let edge = 50.0_f64 / 9.0 - 3.0 / 5.0;
            config["layers"]["outer_layer"] =
                (edge + if seed % 2 == 0 { 0.001 } else { -0.001 }).into();
        }
        let Feature::Geode(geode) = Feature::parse(&config, &registries) else {
            unreachable!()
        };
        let mut a = FeatureRandom::new(seed);
        let mut b = FeatureRandom::new(seed);
        let mut fast = Layered::new("stone*384", "minecraft:plains");
        let mut slow = Layered::new("stone*384", "minecraft:plains");
        let at = [seed as i32 * 137 - 1500, 16, -17];
        assert!(geode.place::<true>(&mut fast, &mut a, at));
        assert!(geode.place::<false>(&mut slow, &mut b, at));
        assert_eq!(fast.changed, slow.changed, "seed {seed}");
        assert_eq!(fast.fluid_ticks, slow.fluid_ticks);
        assert_eq!(fast.post_processing, slow.post_processing);
        assert_eq!(a.next_i64(), b.next_i64());
    }
}

/// The probe's geodes beside one column of air, four blocks tall. Seed 5
/// has one distribution point in the air and is placed; seed 7 has two,
/// which is over the feature's threshold, and vanilla writes nothing.
#[test]
fn geodes_give_up_with_two_points_in_air() {
    let registries = WORLDGEN.registries();
    let feature = Feature::parse(&serde_json::json!("minecraft:amethyst_geode"), &registries);
    let terrain = "bedrock,deepslate*60,stone*60 / 4..4 4..4 : \
                   bedrock,deepslate*60,stone*7,air*4,stone*49";
    let mut level = Layered::new(terrain, "minecraft:plains");
    let mut random = FeatureRandom::new(5);
    assert!(feature.place(&mut level, &mut random, [0, 0, 0], &|_, _| false));
    let counts = census(&level).0;
    assert_eq!(counts["minecraft:amethyst_block"], 240);
    assert_eq!(counts["minecraft:calcite"], 299);
    assert_eq!(counts["minecraft:smooth_basalt"], 338);

    let mut level = Layered::new(terrain, "minecraft:plains");
    let mut random = FeatureRandom::new(7);
    assert!(!feature.place(&mut level, &mut random, [0, 0, 0], &|_, _| false));
    assert!(level.changed.is_empty());
}

#[test]
fn sculk_cursor_can_pass_a_sensor_from_the_side() {
    use crate::sculk::step_is_clear;

    // The deep dark probe's cursor could pass a sensor's side. The sensor's
    // base stopped it from squeezing past the adjacent deepslate.
    let level = Layered::new(
        "air / 0..0 0..0 : air*63,deepslate,sculk,sculk_sensor \
         / 0..0 -1..-1 : air*64,deepslate,sculk \
         / 1..1 0..0 : air*64,sculk_sensor",
        "minecraft:deep_dark",
    );
    assert!(!step_is_clear(&level, [0, 0, 0], [0, 1, -1]));
    assert!(step_is_clear(&level, [0, 0, 0], [1, -1, 0]));
}

/// Patch start checks accept sculk, sculk veins and air or source water beside
/// a full collision cube. Rejected starts consume no random draws.
#[test]
fn sculk_patch_start_predicate() {
    use crate::sculk::SculkPatch;

    let patch = SculkPatch::parse(&serde_json::json!({
        "charge_count": 1,
        "amount_per_charge": 1,
        "spread_attempts": 1,
        "growth_rounds": 0,
        "spread_rounds": 1,
    }));

    for terrain in [
        "air",
        "air / 0..0 0..0 : air*63,stone_slab[type=top]",
        "bedrock,deepslate*63,sculk_catalyst",
        "bedrock,deepslate*63,water[level=1]",
        "bedrock,deepslate*63,glow_lichen[down=true]",
    ] {
        let mut level = Layered::new(terrain, "minecraft:deep_dark");
        let mut random = FeatureRandom::new(1);
        assert!(
            !patch.place(&mut level, &mut random, [0, 0, 0]),
            "expected rejection on {terrain}"
        );
        assert!(level.changed.is_empty());
        assert_eq!(random.next_i64(), FeatureRandom::new(1).next_i64());
    }

    for terrain in [
        "bedrock,deepslate*63,air",
        "air / 0..0 0..0 : air*63,stone_slab[type=double]",
        "bedrock,deepslate*63,water",
        "bedrock,deepslate*63,sculk",
        "bedrock,deepslate*63,sculk_vein[down=true]",
    ] {
        let mut level = Layered::new(terrain, "minecraft:deep_dark");
        let mut random = FeatureRandom::new(1);
        assert!(
            patch.place(&mut level, &mut random, [0, 0, 0]),
            "expected start on {terrain}"
        );
    }
}

/// Veins wrap around an adjacent non-sturdy block such as a waterlogged big
/// dripleaf, and scrubbing after a conversion uses the pre-conversion vein
/// state so a face added back onto the discharging cell is dropped.
#[test]
fn sculk_vein_corner_wrap_and_stale_scrub() {
    use crate::sculk::SculkPatch;

    let patch = SculkPatch::parse(&serde_json::json!({
        "charge_count": 1,
        "amount_per_charge": 2,
        "spread_attempts": 1,
        "growth_rounds": 0,
        "spread_rounds": 1,
    }));

    // Corner wrap through waterlogged big_dripleaf at (1, 0, 0) onto the east
    // face of obsidian at (0, -1, 0), placing a waterlogged west vein at (1, -1, 0).
    let mut level = Layered::new(
        "air / 0..0 0..0 : air*63,obsidian,sculk_vein[down=true] \
         / 1..1 0..0 : air*63,water,big_dripleaf[waterlogged=true]",
        "minecraft:deep_dark",
    );
    let mut random = FeatureRandom::new(1);
    assert!(patch.place(&mut level, &mut random, [0, 0, 0]));
    assert_eq!(
        describe(level.block(1, -1, 0)),
        "minecraft:sculk_vein[down=false,east=false,north=false,south=false,up=false,waterlogged=true,west=true]"
    );

    // A sturdy block at (1, 0, 0) stops the corner wrap to (1, -1, 0).
    let mut level = Layered::new(
        "air / 0..0 0..0 : air*63,obsidian,sculk_vein[down=true] \
         / 1..1 0..0 : air*63,water,obsidian",
        "minecraft:deep_dark",
    );
    let mut random = FeatureRandom::new(1);
    assert!(patch.place(&mut level, &mut random, [0, 0, 0]));
    assert_eq!(describe(level.block(1, -1, 0)), "minecraft:water[level=0]");

    // Pre-conversion vein state is `[east=true]`; `expand_vein_all` adds `down`
    // (skipping `west`, opposite `east`), then converting `(0, -1, 0)` adds
    // `west` onto `(0, 0, 0)`. Scrubbing the pre-conversion `[down, east]`
    // state drops that newly added `west` face and leaves air.
    let mut level = Layered::new(
        "air / 0..0 0..0 : air*63,deepslate,sculk_vein[east=true] \
         / 1..1 0..0 : air*64,sculk \
         / -1..-1 0..0 : air*64,deepslate",
        "minecraft:deep_dark",
    );
    let mut random = FeatureRandom::new(1);
    assert!(patch.place(&mut level, &mut random, [0, 0, 0]));
    assert_eq!(describe(level.block(0, -1, 0)), "minecraft:sculk");
    assert_eq!(describe(level.block(0, 0, 0)), "minecraft:air");
}

/// When growth is blocked above sculk, the 1/10 decay roll sheds charge
/// quadratically with 3D Euclidean distance from the origin, clamped to
/// `[1, 24]` and capped at half the current charge (minimum loss 1).
#[test]
fn sculk_growth_charge_decays_with_distance() {
    use crate::sculk::{GENERATED, feed_sculk};

    let mut level = Layered::new("deepslate*128", "minecraft:deep_dark");
    // Find a seed whose first two draws trigger both `below(5) == 0` and `below(10) == 0`.
    let seed = (0_i64..10_000)
        .find(|&s| {
            let mut r = FeatureRandom::new(s);
            r.below(5) == 0 && r.below(10) == 0
        })
        .expect("seed triggering blocked-growth decay");

    for (pos, expected) in [
        ([0, 0, 0], 199),   // d = 0 -> clamped to 1 -> min loss 1
        ([1, 0, 0], 199),   // d = 1 -> t = 0 -> min loss 1
        ([12, 0, 0], 178),  // d = 12 -> floor(200 * 0.5 * (11/23)^2) = 22
        ([24, 0, 0], 100),  // d = 24 -> t = 1 -> half of 200 = 100
        ([30, 0, 0], 100),  // d > 24 -> clamped to 1 -> still 100
        ([12, 16, 0], 132), // 3D distance = 20 -> floor(200 * 0.5 * (19/23)^2) = 68
    ] {
        let mut random = FeatureRandom::new(seed);
        let remaining = feed_sculk(&mut level, &mut random, pos, [0, 0, 0], 200, &GENERATED);
        assert_eq!(remaining, expected, "pos {pos:?}");
    }
}

#[derive(Default)]
struct Trial {
    blocks: BTreeMap<[i32; 3], String>,
    next_random: Option<i64>,
    entities: BTreeMap<[i32; 3], Compound>,
    crystals: Vec<[f64; 3]>,
}

/// Runs every experiment of every dump and lists those whose blocks differ.
#[test]
fn places_match_vanilla() {
    let Ok(dir) = std::env::var("GLOWBERRY_FEATURE_PROBE") else {
        return;
    };
    let dumps = std::path::Path::new(&dir).join("places");
    let experiments = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/feature-probe/places"
    );
    let registries = WORLDGEN.registries();
    let mut checked = 0;
    let mut wrong = Vec::new();
    let mut names: Vec<_> = std::fs::read_dir(experiments)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    names.sort();
    let only = std::env::var_os("GLOWBERRY_FEATURE_PROBE_CASE");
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
            let line = line
                .rsplit_once("[STDOUT]: ")
                .map_or(line, |(_, line)| line);
            if let Some(rest) = line.strip_prefix("experiment ") {
                runs.entry(rest.to_owned())
                    .or_default()
                    .push_back(Trial::default());
                current = Some(rest.to_owned());
            } else if let Some(rest) = line.strip_prefix("entity ")
                && let Some(trial) = current
                    .as_ref()
                    .and_then(|name| runs.get_mut(name)?.back_mut())
            {
                let mut coords = rest.split_whitespace();
                trial.crystals.push(std::array::from_fn(|_| {
                    coords.next().unwrap().parse().unwrap()
                }));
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
        let mut nether = false;
        for line in std::fs::read_to_string(input).unwrap().lines() {
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            // The noise settings of the generator the experiments after it ran with.
            if let Some(settings) = line.strip_prefix("generator ") {
                nether = settings.trim() == "minecraft:nether";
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
                if nether {
                    level.sea_level = 32;
                    level.generation = Bounds {
                        min_y: 0,
                        max_y: 127,
                    };
                }
                let mut random = FeatureRandom::new(seed);
                // A registered placed feature passes the biome filter where
                // the biome lists it, as decoration checks; an inline one never.
                let listed = fields[4].starts_with("minecraft:")
                    && WORLDGEN.0["biome"][fields[3]]["features"]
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
                assert_eq!(level.crystals, trial.crystals, "{name} crystal positions");
                let theirs = trial.blocks;
                let ours: BTreeMap<[i32; 3], String> = level
                    .changed
                    .iter()
                    .filter(|(pos, state)| **state != level.layer(**pos))
                    .map(|(pos, state)| (*pos, describe(*state)))
                    .collect();
                checked += 1;
                let entities_differ = level.entities != trial.entities;
                if ours != theirs || next_mismatch.is_some() || entities_differ {
                    if entities_differ {
                        eprintln!(
                            "{name}: block entities differ\nGlowberry: {:?}\nVanilla: {:?}",
                            level.entities, trial.entities
                        );
                    }
                    if std::env::var_os("GLOWBERRY_PROBE_VERBOSE").is_some() {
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
