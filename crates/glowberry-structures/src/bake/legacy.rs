//! The previous generated tables, compiled only for the migration comparison.
#![allow(dead_code)]

use glowberry_data::{BlockState, TagKey};
use glowberry_terrain::Adjustment;

/// One entry of the structure registry.
#[derive(Debug)]
pub struct Definition {
    pub id: &'static str,
    /// The decoration step its pieces are placed in.
    pub step: usize,
    pub biomes: Biomes,
    pub kind: Kind,
}

/// The biomes a structure may start in.
#[derive(Debug)]
pub enum Biomes {
    Tag(TagKey),
    List(&'static [&'static str]),
}

/// What a structure is, with its settings. `Unsupported` kinds never start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Igloo,
    SwampHut,
    DesertPyramid,
    JungleTemple,
    BuriedTreasure,
    Shipwreck {
        beached: bool,
    },
    OceanRuin {
        warm: bool,
        /// The chance of a large ruin.
        large: f32,
        /// The chance a large ruin has small ones around it.
        cluster: f32,
    },
    RuinedPortal {
        /// The ways it may stand, one of which a start draws by weight.
        setups: &'static [PortalSetup],
    },
    Jigsaw(Settings),
    Stronghold,
    Fortress,
    Mineshaft {
        mesa: bool,
    },
    Monument,
    Mansion,
    NetherFossil {
        /// The lowest height a start draws.
        lowest: i32,
        /// How far below the top of the terrain the highest is.
        below_top: i32,
    },
    Unsupported,
}

/// One way a ruined portal may stand and look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PortalSetup {
    pub ground: PortalGround,
    pub weight: f32,
    /// The chance its template's air is carved out of the ground.
    pub air_pocket: f32,
    pub mossiness: f32,
    pub overgrown: bool,
    pub vines: bool,
    /// Whether a cold biome leaves it without lava.
    pub can_be_cold: bool,
    pub blackstone: bool,
}

/// Where a ruined portal looks for its height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortalGround {
    Surface,
    PartlyBuried,
    OceanFloor,
    Mountain,
    Underground,
    Nether,
}

/// A structure set: structures that share one grid of possible starts.
#[derive(Debug)]
pub struct Set {
    pub id: &'static str,
    /// `None` for placements not worked out yet.
    pub spread: Option<Spread>,
    pub rings: Option<RingSpread>,
    /// Indices into [`STRUCTURES`] with their weights.
    pub structures: &'static [(u16, i32)],
}

/// Starts distributed around the origin in concentric bands.
#[derive(Clone, Copy, Debug)]
pub struct RingSpread {
    pub distance: i32,
    pub spread: usize,
    pub count: usize,
    pub preferred: TagKey,
}

/// A random spread: one possible start in each `spacing` by `spacing`
/// square of chunks, kept `separation` chunks clear of the next square.
#[derive(Clone, Copy, Debug)]
pub struct Spread {
    pub spacing: i32,
    pub separation: i32,
    pub salt: i32,
    /// Whether offsets are the mean of two draws.
    pub triangular: bool,
    /// The share of possible starts that are kept.
    pub frequency: f32,
    pub reduction: Reduction,
    /// Another set whose candidate chunks keep this set away, and the distance in chunks.
    pub exclusion: Option<(u16, i32)>,
}

/// How a spread's frequency is rolled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reduction {
    /// Unchecked against vanilla, so only baked where the frequency is one.
    Default,
    /// One roll for each 16 by 16 chunk region: pillager outposts.
    Regional,
    /// Seeded from the chunk and a fixed salt: buried treasure's.
    Salted,
    /// A draw from the same seed a carver uses in that chunk.
    ChunkSeed,
}

include!(concat!(env!("OUT_DIR"), "/sets.rs"));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub pool: &'static str,
    pub depth: u8,
    pub distance: i32,
    pub heights: [i32; 2],
    pub reserve: bool,
    pub project: bool,
    pub anchor: Option<&'static str>,
    pub padding: i32,
    pub keep_water: bool,
    pub aliases: &'static [&'static [AliasChoice]],
    /// How the terrain is shaped round its pieces, if it is.
    pub adjustment: Option<Adjustment>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AliasChoice {
    pub maps: &'static [(&'static str, &'static str)],
    pub weight: i32,
}

#[derive(Debug)]
struct Pool {
    fallback: &'static str,
    entries: &'static [(u16, u16)],
}

#[derive(Debug)]
struct Element {
    asset: &'static str,
    processors: &'static str,
    projection: &'static str,
    kind: &'static str,
    children: &'static [u16],
}

#[derive(Debug)]
enum Pattern {
    Any,
    Block(BlockState),
    State(BlockState),
    Tag(TagKey),
    Chance(BlockState, f32),
}

#[derive(Debug)]
struct Fade {
    far: i32,
    most: f32,
}

#[derive(Debug)]
struct Rule {
    input: Pattern,
    location: Pattern,
    fade: Option<Fade>,
    output: BlockState,
}

#[derive(Debug)]
enum Processor {
    Rules(&'static [Rule]),
    Loss {
        integrity: f32,
        filter: Option<TagKey>,
    },
    Protected(TagKey),
    Capped {
        rule: Rule,
        limit: usize,
        loot: &'static str,
    },
}

include!(concat!(env!("OUT_DIR"), "/jigsaw.rs"));

#[test]
fn agrees_with_the_static_tables() {
    assert_eq!(super::structures().len(), STRUCTURES.len());
    for (view, old) in super::structures().zip(STRUCTURES) {
        assert_eq!(view.id(), old.id);
        assert_eq!(view.step(), old.step, "{}", old.id);
        use crate::definition as new;
        match (view.biomes(), &old.biomes) {
            (new::Biomes::Tag(view), Biomes::Tag(old)) => assert_eq!(view, *old),
            (new::Biomes::List(view), Biomes::List(old)) => {
                let actual: Vec<_> = view.names().collect();
                assert_eq!(actual, *old);
            }
            other => panic!("biomes differ for {}: {other:?}", old.id),
        }
        match (view.kind(), old.kind) {
            (new::Kind::Jigsaw(view), Kind::Jigsaw(old)) => {
                assert_eq!(view.pool, old.pool);
                assert_eq!(view.depth, old.depth);
                assert_eq!(view.distance, old.distance);
                assert_eq!(view.heights, old.heights);
                assert_eq!(view.reserve, old.reserve);
                assert_eq!(view.project, old.project);
                assert_eq!(view.anchor, old.anchor);
                assert_eq!(view.padding, old.padding);
                assert_eq!(view.keep_water, old.keep_water);
                assert_eq!(view.adjustment, old.adjustment);
                let aliases: Vec<Vec<_>> = view
                    .aliases
                    .groups()
                    .map(|group| {
                        group
                            .choices()
                            .map(|choice| (choice.weight(), choice.maps().collect::<Vec<_>>()))
                            .collect()
                    })
                    .collect();
                let old_aliases: Vec<Vec<_>> = old
                    .aliases
                    .iter()
                    .map(|group| {
                        group
                            .iter()
                            .map(|choice| (choice.weight, choice.maps.to_vec()))
                            .collect()
                    })
                    .collect();
                assert_eq!(aliases, old_aliases);
            }
            (new::Kind::RuinedPortal { setups }, Kind::RuinedPortal { setups: old }) => {
                assert_eq!(
                    format!("{:?}", setups.iter().collect::<Vec<_>>()),
                    format!("{old:?}")
                );
            }
            (view, old_kind) => {
                assert_eq!(format!("{view:?}"), format!("{old_kind:?}"), "{}", old.id)
            }
        }
    }

    assert_eq!(super::sets().len(), SETS.len());
    for (view, old) in super::sets().zip(SETS) {
        assert_eq!(view.id, old.id);
        assert_eq!(
            format!("{:?}", view.spread),
            format!("{:?}", old.spread),
            "{}",
            old.id
        );
        assert_eq!(
            format!("{:?}", view.rings),
            format!("{:?}", old.rings),
            "{}",
            old.id
        );
        let actual: Vec<_> = view
            .structures
            .iter()
            .map(|member| (member.structure, member.weight))
            .collect();
        assert_eq!(actual, old.structures);
    }

    let root = super::jigsaw();
    let pools = root.slice(root.pools);
    assert_eq!(pools.len(), POOLS.len());
    for (view, (id, old)) in pools.iter().zip(POOLS) {
        assert_eq!(root.str(view.id), *id);
        let pool = super::pool(id).unwrap();
        assert_eq!(pool.fallback, old.fallback);
        let actual: Vec<_> = pool
            .entries
            .iter()
            .map(|&[element, weight]| (element, weight))
            .collect();
        assert_eq!(actual, old.entries, "{id}");
    }

    assert_eq!(super::elements().len(), ELEMENTS.len());
    for (view, old) in super::elements().zip(ELEMENTS) {
        assert_eq!(
            view.key(),
            (old.asset, old.processors, old.projection, old.kind)
        );
        assert_eq!(view.children, old.children);
    }

    let processors = root.slice(root.processors);
    assert_eq!(processors.len(), PROCESSORS.len());
    for (view, (id, old)) in processors.iter().zip(PROCESSORS) {
        assert_eq!(root.str(view.id), *id);
        assert_eq!(
            format!("{:?}", super::processors(id)),
            format!("{old:?}"),
            "{id}"
        );
    }
}
