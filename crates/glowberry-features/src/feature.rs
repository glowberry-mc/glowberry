//! Configured features: what a placed feature does at each position its
//! placement yields.

use glowberry_data::{
    BlockState,
    block::{PALE_MOSS_CARPET, SMALL_DRIPLEAF, TALL_SEAGRASS, WATER},
};
use serde_json::Value;

use crate::{
    Worldgen,
    cave::Cave,
    crevasse::Crevasse,
    decoration::{FeatureWorld, Stir},
    fossil::Fossil,
    iceberg::Iceberg,
    mushroom::HugeMushroom,
    nether::{Columns, Delta, HugeFungus, PatchySquare, Pillar, ReplaceBlob},
    ocean::{BlockColumn, CoralClaw, CoralTree, UnderwaterMagma},
    ore::Ore,
    placement::{self, Modifier},
    provider::StateProvider,
    random::FeatureRandom,
    sculk::SculkPatch,
    spike::Spike,
    surface::Surface,
    template::TemplateFeature,
    tree::{Fallen, Tree},
    underground::{Geode, MonsterRoom, SculkVein},
};

/// Whether a position's biome lists the top placed feature being run.
pub type InBiome<'a, L> = &'a dyn Fn(&L, [i32; 3]) -> bool;

/// The registries features refer to each other through.
pub struct Registries<'a> {
    pub features: &'a Value,
    pub placed: &'a Value,
    pub providers: &'a Value,
    pub processors: &'a Value,
}

impl Registries<'_> {
    pub fn provider(&self, json: &Value) -> StateProvider {
        StateProvider::parse(json, self.providers)
    }
}

/// A feature with the placement that positions it.
#[derive(Debug)]
pub struct Placed {
    pub chain: Box<[Modifier]>,
    pub feature: Feature,
}

/// The flowers bone meal can grow on grass, shared between biomes.
pub struct Flowers {
    choices: Box<[Feature]>,
    by_biome: Box<[Box<[usize]>]>,
}

impl Flowers {
    pub fn pick(&self, biome: u16, random: &mut FeatureRandom) -> Option<&Feature> {
        let candidates = self.by_biome.get(usize::from(biome))?;
        if candidates.is_empty() {
            return None;
        }
        let pick = random.below(candidates.len() as i32);
        Some(&self.choices[candidates[pick as usize]])
    }
}

impl Worldgen {
    /// Follow the biome's placed features back to the tagged configurations.
    /// A dose uses the block provider directly, without the decoration filters.
    pub fn flowers(&self) -> Flowers {
        let tagged = self.0["bone_meal_flowers"].as_array().unwrap();
        let registry = glowberry_data::SyncedRegistry::get("minecraft:worldgen/biome").unwrap();
        let by_biome = registry
            .entries
            .iter()
            .map(|&name| {
                self.0["biome"][name]["features"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|step| step.as_array().unwrap())
                    .filter_map(|placed| {
                        let feature = &self.0["placed_feature"][placed.as_str()?]["feature"];
                        tagged.iter().position(|id| id == feature)
                    })
                    .collect()
            })
            .collect();
        let choices = tagged
            .iter()
            .map(|id| Feature::parse(id, &self.registries()))
            .collect();
        Flowers { choices, by_biome }
    }

    /// A configured feature without the placement filters used by decoration.
    pub fn configured_feature(&self, id: &str) -> Feature {
        Feature::parse(&Value::String(id.to_owned()), &self.registries())
    }

    /// Every configured feature's id, sorted. Needs nothing parsed.
    pub fn feature_ids() -> impl Iterator<Item = &'static str> {
        crate::bake::feature_ids()
    }

    /// Loads named placed features used by structure pools.
    pub fn structure_features<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> Vec<(&'a str, Placed)> {
        let registries = self.registries();
        ids.into_iter()
            .map(|id| {
                (
                    id,
                    Placed::parse(&Value::String(id.to_owned()), &registries),
                )
            })
            .collect()
    }
}

impl Placed {
    /// A feature that runs once, at the chunk's lowest corner.
    pub(crate) fn unfiltered(feature: Feature) -> Self {
        Self {
            chain: Box::new([]),
            feature,
        }
    }

    /// Loads named placed features used by structure pools.
    /// To share definitions, use [`Worldgen::structure_features`].
    pub fn for_structures<'a>(ids: impl IntoIterator<Item = &'a str>) -> Vec<(&'a str, Self)> {
        Worldgen::load().structure_features(ids)
    }

    /// A placed feature by id, or inline.
    pub fn parse(json: &Value, registries: &Registries<'_>) -> Self {
        let json = match json {
            Value::String(id) => registries
                .placed
                .get(id)
                .unwrap_or_else(|| panic!("no placed feature {id}")),
            inline => inline,
        };
        Self {
            chain: json["placement"]
                .as_array()
                .expect("a placement list")
                .iter()
                .map(Modifier::parse)
                .collect(),
            feature: Feature::parse(&json["feature"], registries),
        }
    }

    /// Runs the placement from `origin` and the feature wherever it lands.
    /// Whether the feature placed anything.
    pub fn place<L: FeatureWorld>(
        &self,
        level: &mut L,
        random: &mut FeatureRandom,
        origin: [i32; 3],
        in_biome: InBiome<'_, L>,
    ) -> bool {
        let mut any = false;
        placement::run(
            &self.chain,
            level,
            random,
            origin,
            in_biome,
            &mut |level, random, pos| {
                any |= self.feature.place(level, random, pos, in_biome);
            },
        );
        any
    }
}

#[derive(Debug)]
pub enum Feature {
    NoOp,
    EndIsland,
    EndPlatform,
    /// What a player starts on in an empty world.
    VoidPlatform,
    EndSpike,
    EndGateway {
        exit: Option<[i32; 3]>,
        exact: bool,
    },
    EndPodium {
        active: bool,
    },
    ChorusPlant,
    SimpleBlock {
        provider: StateProvider,
        schedule_tick: bool,
    },
    /// Tries each entry's chance in turn, else the default.
    RandomSelector(Box<[(f32, Placed)]>, Box<Placed>),
    SimpleRandomSelector(Box<[Placed]>),
    /// Entries with cumulative weights, picked by one draw below the total.
    WeightedSelector(Box<[(Placed, i32)]>, i32),
    BooleanSelector(Box<[Placed; 2]>),
    /// Each in turn until one fails.
    Sequence(Box<[Placed]>),
    /// Each in turn, whatever happens.
    Overlay(Box<[Placed]>),
    Ore(Ore),
    Tree(Box<Tree>),
    Fallen(Box<Fallen>),
    Mushroom(Box<HugeMushroom>),
    Surface(Box<Surface>),
    Cave(Cave),
    BlockColumn(Box<BlockColumn>),
    CoralTree(CoralTree),
    CoralClaw(CoralClaw),
    UnderwaterMagma(UnderwaterMagma),
    BonusChest,
    MonsterRoom,
    SculkVein(Box<SculkVein>),
    SculkPatch(SculkPatch),
    Geode(Box<Geode>),
    Fossil(Box<Fossil>),
    Template(TemplateFeature),
    Iceberg(Iceberg),
    Spike(Box<Spike>),
    Crevasse(Box<Crevasse>),
    HugeFungus(Box<HugeFungus>),
    ReplaceBlob(ReplaceBlob),
    Delta(Box<Delta>),
    Columns(Box<Columns>),
    Pillar(Box<Pillar>),
    PatchySquare(Box<PatchySquare>),
    /// Fills the air of one layer of the chunk, `height` above the bottom
    /// of the world.
    Layer {
        height: i32,
        state: BlockState,
    },
    /// Kinds not done yet. They place nothing.
    Unsupported(Box<str>),
}

impl Feature {
    pub fn parse(json: &Value, registries: &Registries<'_>) -> Self {
        let id = json.as_str();
        let json = match json {
            Value::String(id) => registries
                .features
                .get(id)
                .unwrap_or_else(|| panic!("no feature {id}")),
            inline => inline,
        };
        let placed_list = |value: &Value| -> Box<[Placed]> {
            match value {
                Value::Array(list) => list.iter().map(|p| Placed::parse(p, registries)).collect(),
                single => Box::new([Placed::parse(single, registries)]),
            }
        };
        match json["type"].as_str().expect("a feature type") {
            "minecraft:bonus_chest" => Self::BonusChest,
            "minecraft:no_op" => Self::NoOp,
            "minecraft:simple_block" => Self::SimpleBlock {
                provider: registries.provider(&json["to_place"]),
                schedule_tick: json["schedule_tick"] == true,
            },
            "minecraft:random_selector" => Self::RandomSelector(
                json["features"]
                    .as_array()
                    .expect("features")
                    .iter()
                    .map(|entry| {
                        let chance = entry["chance"].as_f64().expect("a chance") as f32;
                        (chance, Placed::parse(&entry["feature"], registries))
                    })
                    .collect(),
                Box::new(Placed::parse(&json["default"], registries)),
            ),
            "minecraft:simple_random_selector" => {
                Self::SimpleRandomSelector(placed_list(&json["features"]))
            }
            "minecraft:weighted_random_selector" => {
                let mut total = 0;
                let entries = json["features"]
                    .as_array()
                    .expect("features")
                    .iter()
                    .map(|entry| {
                        total += entry["weight"].as_i64().expect("a weight") as i32;
                        (Placed::parse(&entry["data"], registries), total)
                    })
                    .collect();
                Self::WeightedSelector(entries, total)
            }
            "minecraft:random_boolean_selector" => Self::BooleanSelector(Box::new([
                Placed::parse(&json["feature_true"], registries),
                Placed::parse(&json["feature_false"], registries),
            ])),
            "minecraft:sequence" => Self::Sequence(placed_list(&json["features"])),
            "minecraft:overlay" => Self::Overlay(placed_list(&json["features"])),
            "minecraft:ore" | "minecraft:scattered_ore" => Self::Ore(Ore::parse(json)),
            "minecraft:tree" => Self::Tree(Box::new(Tree::parse(json, registries))),
            "minecraft:fallen_tree" => Self::Fallen(Box::new(Fallen::parse(json, registries))),
            "minecraft:block_column" if id == Some("minecraft:kelp") => {
                Self::BlockColumn(Box::new(BlockColumn::parse(json, registries)))
            }
            "minecraft:multiface_growth"
                if json["block"].as_str() == Some("minecraft:sculk_vein") =>
            {
                Self::SculkVein(Box::new(SculkVein::parse(json)))
            }
            kind @ ("minecraft:block_column"
            | "minecraft:vegetation_patch"
            | "minecraft:waterlogged_vegetation_patch"
            | "minecraft:root_system"
            | "minecraft:multiface_growth"
            | "minecraft:speleothem"
            | "minecraft:speleothem_cluster"
            | "minecraft:large_speleothem") => Self::Cave(Cave::parse(kind, json, registries)),
            kind @ ("minecraft:huge_red_mushroom" | "minecraft:huge_brown_mushroom") => {
                Self::Mushroom(Box::new(HugeMushroom::parse(
                    json,
                    registries,
                    kind.ends_with("red_mushroom"),
                )))
            }
            kind @ ("minecraft:disk"
            | "minecraft:freeze_top_layer"
            | "minecraft:vines"
            | "minecraft:block_pile"
            | "minecraft:bamboo"
            | "minecraft:lake"
            | "minecraft:spring_feature"
            | "minecraft:blue_ice"
            | "minecraft:random_neighbor_spread"
            | "minecraft:block_blob") => {
                Self::Surface(Box::new(Surface::parse(kind, json, registries)))
            }
            "minecraft:coral_tree" => Self::CoralTree(CoralTree::parse(json, registries)),
            "minecraft:coral_claw" => Self::CoralClaw(CoralClaw::parse(json, registries)),
            "minecraft:underwater_magma" => Self::UnderwaterMagma(UnderwaterMagma::parse(json)),
            "minecraft:monster_room" => Self::MonsterRoom,
            "minecraft:end_island" => Self::EndIsland,
            "minecraft:end_platform" => Self::EndPlatform,
            "minecraft:void_start_platform" => Self::VoidPlatform,
            "minecraft:end_spike" => Self::EndSpike,
            "minecraft:end_gateway" => Self::EndGateway {
                exit: json
                    .get("exit")
                    .map(|pos| serde_json::from_value(pos.clone()).expect("gateway exit")),
                exact: json["exact"] == true,
            },
            "minecraft:end_podium" => Self::EndPodium {
                active: json["active"] == true,
            },
            "minecraft:chorus_plant" => Self::ChorusPlant,
            "minecraft:sculk_patch" => Self::SculkPatch(SculkPatch::parse(json)),
            "minecraft:geode" => Self::Geode(Box::new(Geode::parse(json, registries))),
            "minecraft:fossil" => Self::Fossil(Box::new(Fossil::parse(json, registries))),
            "minecraft:template" => TemplateFeature::parse(json).map_or_else(
                || Self::Unsupported("minecraft:template".into()),
                Self::Template,
            ),
            "minecraft:iceberg" => Self::Iceberg(Iceberg::parse(json)),
            "minecraft:spike" => Self::Spike(Box::new(Spike::parse(json))),
            "minecraft:crevasse" => Self::Crevasse(Box::new(Crevasse::parse(json))),
            "minecraft:netherrack_replace_blobs" => Self::ReplaceBlob(ReplaceBlob::parse(json)),
            "minecraft:delta_feature" => Self::Delta(Box::new(Delta::parse(json))),
            "minecraft:stepped_column_cluster" => Self::Columns(Box::new(Columns::parse(json))),
            "minecraft:single_block_pillar" => {
                Self::Pillar(Box::new(Pillar::parse(json, registries)))
            }
            "minecraft:projected_random_patchy_square" => {
                Self::PatchySquare(Box::new(PatchySquare::parse(json, registries)))
            }
            "minecraft:huge_fungus" => Self::HugeFungus(Box::new(HugeFungus::parse(json))),
            other => Self::Unsupported(other.into()),
        }
    }

    pub fn place<L: FeatureWorld>(
        &self,
        level: &mut L,
        random: &mut FeatureRandom,
        pos: [i32; 3],
        in_biome: InBiome<'_, L>,
    ) -> bool {
        if let Some(stir) = self.stir() {
            level.stir(stir);
        }
        match self {
            Self::NoOp => true,
            Self::Layer { height, state } => {
                let y = level.bounds().min_y + height;
                for x in pos[0]..pos[0] + 16 {
                    for z in pos[2]..pos[2] + 16 {
                        if level.block(x, y, z).data().is_air() {
                            level.set_block(x, y, z, *state);
                        }
                    }
                }
                true
            }
            Self::EndIsland => crate::end::island(level, random, pos),
            Self::EndPlatform => crate::end::platform(level, pos),
            Self::VoidPlatform => {
                // Each chunk places its own part of the square around (8, 8),
                // wherever in the chunk a command asks for it.
                let [x, z] = [pos[0] & !15, pos[2] & !15];
                let y = pos[1] + 3;
                for x in x.max(-8)..=(x + 15).min(24) {
                    for z in z.max(-8)..=(z + 15).min(24) {
                        let state = if [x, z] == [8, 8] {
                            glowberry_data::block::COBBLESTONE
                        } else {
                            glowberry_data::block::STONE
                        };
                        level.set_block(x, y, z, state);
                    }
                }
                true
            }
            Self::EndSpike => crate::end::spikes(level, random, pos),
            Self::EndGateway { exit, exact } => crate::end::gateway(level, pos, *exit, *exact),
            Self::EndPodium { active } => {
                use glowberry_data::block::{AIR, END_PORTAL, END_STONE};
                crate::end::podium(pos, *active, |[x, y, z], state| {
                    if *active {
                        // The fountain a dragon opens clears its site.
                        level.stir(match state {
                            AIR | END_PORTAL | END_STONE => Stir::Breaks,
                            _ => Stir::Shapes,
                        });
                    }
                    level.set_block(x, y, z, state);
                    if state == glowberry_data::block::END_PORTAL {
                        level.set_block_entity(
                            [x, y, z],
                            "minecraft:end_portal",
                            glowberry_nbt::Compound::new(),
                        );
                    }
                });
                true
            }
            Self::ChorusPlant => crate::end::chorus(level, random, pos),
            Self::SimpleBlock {
                provider,
                schedule_tick,
            } => {
                let placed = simple_block(provider, level, random, pos);
                if placed && *schedule_tick {
                    let [x, y, z] = pos;
                    let block = level.block(x, y, z).block();
                    level.schedule_block_tick(x, y, z, block);
                }
                placed
            }
            Self::RandomSelector(entries, default) => {
                for (chance, entry) in entries {
                    if random.next_f32() < *chance {
                        return entry.place(level, random, pos, in_biome);
                    }
                }
                default.place(level, random, pos, in_biome)
            }
            Self::SimpleRandomSelector(entries) => {
                let pick = random.below(entries.len() as i32) as usize;
                entries[pick].place(level, random, pos, in_biome)
            }
            Self::WeightedSelector(entries, total) => {
                let roll = random.below(*total);
                entries
                    .iter()
                    .find(|(_, upto)| roll < *upto)
                    .is_some_and(|(entry, _)| entry.place(level, random, pos, in_biome))
            }
            Self::BooleanSelector(pair) => {
                let pick = usize::from(!random.next_bool());
                pair[pick].place(level, random, pos, in_biome)
            }
            Self::Sequence(steps) => steps
                .iter()
                .all(|step| step.place(level, random, pos, in_biome)),
            Self::Overlay(layers) => layers.iter().fold(false, |any, layer| {
                layer.place(level, random, pos, in_biome) | any
            }),
            Self::Ore(ore) => ore.place::<true>(level, random, pos),
            Self::Tree(tree) => tree.place(level, random, pos),
            Self::Fallen(fallen) => fallen.place(level, random, pos),
            Self::Mushroom(mushroom) => mushroom.place(level, random, pos),
            Self::Surface(surface) => surface.place(level, random, pos),
            Self::Cave(cave) => cave.place(level, random, pos, in_biome),
            Self::BlockColumn(column) => column.place(level, random, pos),
            Self::CoralTree(tree) => tree.place(level, random, pos, in_biome),
            Self::CoralClaw(claw) => claw.place(level, random, pos, in_biome),
            Self::UnderwaterMagma(magma) => magma.place(level, random, pos),
            Self::BonusChest => crate::surface::bonus_chest(level, random, pos),
            Self::MonsterRoom => MonsterRoom.place(level, random, pos),
            Self::SculkVein(vein) => vein.place(level, random, pos),
            Self::SculkPatch(patch) => patch.place(level, random, pos),
            Self::Geode(geode) => geode.place::<true>(level, random, pos),
            Self::Fossil(fossil) => fossil.place(level, random, pos),
            Self::Template(template) => template.place(level, random, pos),
            Self::Iceberg(iceberg) => iceberg.place(level, random, pos),
            Self::Spike(spike) => spike.place(level, random, pos),
            Self::Crevasse(crevasse) => crevasse.place(level, random, pos),
            Self::HugeFungus(fungus) => fungus.place(level, random, pos),
            Self::ReplaceBlob(blob) => blob.place(level, random, pos),
            Self::Delta(delta) => delta.place(level, random, pos),
            Self::Columns(columns) => columns.place(level, random, pos),
            Self::Pillar(pillar) => pillar.place(level, random, pos, in_biome),
            Self::PatchySquare(square) => square.place(level, random, pos),
            Self::Unsupported(_) => false,
        }
    }
}

impl Feature {
    /// Whether this crate knows how to place it, whichever part comes up.
    pub fn is_built(&self) -> bool {
        let all = |parts: &[Placed]| parts.iter().all(|part| part.feature.is_built());
        match self {
            Self::Unsupported(_) => false,
            Self::RandomSelector(parts, last) => {
                last.feature.is_built() && parts.iter().all(|(_, part)| part.feature.is_built())
            }
            Self::WeightedSelector(parts, _) => {
                parts.iter().all(|(part, _)| part.feature.is_built())
            }
            Self::BooleanSelector(parts) => all(&parts[..]),
            Self::SimpleRandomSelector(parts) | Self::Sequence(parts) | Self::Overlay(parts) => {
                all(parts)
            }
            _ => true,
        }
    }

    /// Who hears of the blocks it sets, or `None` if it only picks others.
    fn stir(&self) -> Option<Stir> {
        Some(match self {
            Self::RandomSelector(..)
            | Self::SimpleRandomSelector(_)
            | Self::WeightedSelector(..)
            | Self::BooleanSelector(_)
            | Self::Sequence(_)
            | Self::Overlay(_) => return None,
            Self::Ore(_) => Stir::Nothing,
            Self::Tree(_) => Stir::Tree,
            Self::Surface(surface) if matches!(**surface, Surface::Rock { .. }) => Stir::Neighbours,
            Self::Fallen(_)
            | Self::Mushroom(_)
            | Self::HugeFungus(_)
            | Self::EndGateway { .. }
            | Self::SculkVein(_)
            | Self::Cave(Cave::Multiface(_))
            | Self::Template(_)
            | Self::Spike(_)
            | Self::ReplaceBlob(_)
            | Self::Columns(_) => Stir::Neighbours,
            _ => Stir::Shapes,
        })
    }
}

/// One block from `provider`, if it would survive there. Two-block plants
/// get their top half too, when there is room for it.
fn simple_block(
    provider: &StateProvider,
    level: &mut impl FeatureWorld,
    random: &mut FeatureRandom,
    [x, y, z]: [i32; 3],
) -> bool {
    let Some(state) = provider.pick(level, random, [x, y, z]) else {
        return false;
    };
    if !crate::predicate::survives(state, level, [x, y, z]) {
        return false;
    }
    if state.block() == PALE_MOSS_CARPET.block() {
        return pale_carpet(level, [x, y, z]);
    }
    let is_lower = state.get(glowberry_data::property::DOUBLE_BLOCK_HALF)
        == Some(glowberry_data::property::TallHalf::Lower);
    if state.block() == SMALL_DRIPLEAF.block() && is_lower {
        return crate::cave::place_small_dripleaf(level, [x, y, z], state);
    }
    if is_lower {
        let above = level.block(x, y + 1, z);
        if !(above.data().is_replaceable() && above.data().fluid.is_empty()
            || state == TALL_SEAGRASS && above == WATER)
        {
            return false;
        }
        level.set_block(x, y, z, state);
        let upper = state
            .with(
                glowberry_data::property::DOUBLE_BLOCK_HALF,
                glowberry_data::property::TallHalf::Upper,
            )
            .expect("a two-block plant has an upper half");
        level.set_block(x, y + 1, z, upper);
    } else {
        level.set_block(x, y, z, state);
        if [
            glowberry_data::block::RED_MUSHROOM,
            glowberry_data::block::BROWN_MUSHROOM,
        ]
        .contains(&state)
        {
            level.mark_post_processing(x, y, z);
        }
    }
    true
}

/// Each side that can climb a second block gets a separate coin toss.
/// The same carpet grows in a surface patch and beneath a pale oak.
fn pale_carpet(level: &mut impl FeatureWorld, [x, y, z]: [i32; 3]) -> bool {
    use crate::block::{Direction, supports_climber};

    if level.block(x, y - 1, z).data().is_air() {
        return false;
    }
    let mut base = PALE_MOSS_CARPET;
    let room = level.block(x, y + 1, z).data().is_air();
    let available = Direction::HORIZONTAL.map(|side| {
        let [dx, _, dz] = side.offset();
        if !supports_climber(level.block(x + dx, y, z + dz), side.opposite()) {
            return false;
        }
        base = base.with_str(side.name(), "low").unwrap();
        room && supports_climber(level.block(x + dx, y + 1, z + dz), side.opposite())
    });
    let tall = level.with_level_random(|rng| available.map(|side| side && rng.next_bool()));
    if tall.contains(&true) {
        let mut top = PALE_MOSS_CARPET.with_str("bottom", "false").unwrap();
        for (side, climbs) in Direction::HORIZONTAL.into_iter().zip(tall) {
            if climbs {
                base = base.with_str(side.name(), "tall").unwrap();
                top = top.with_str(side.name(), "low").unwrap();
            }
        }
        level.set_block(x, y + 1, z, top);
    }
    level.set_block(x, y, z, base);
    true
}
