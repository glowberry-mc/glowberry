//! Vanilla's structures and structure sets, as the build script bakes them
//! from the data generator's output.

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
    Tag(&'static str),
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
    Unsupported,
}

impl Kind {
    /// Whether the structure's pieces are placed, not only its start
    /// worked out.
    pub fn is_placed(&self) -> bool {
        matches!(
            self,
            Kind::Igloo
                | Kind::SwampHut
                | Kind::BuriedTreasure
                | Kind::DesertPyramid
                | Kind::JungleTemple
                | Kind::Shipwreck { .. }
                | Kind::OceanRuin { .. }
        )
    }
}

/// A structure set: structures that share one grid of possible starts.
#[derive(Debug)]
pub struct Set {
    pub id: &'static str,
    /// `None` for placements not worked out yet.
    pub spread: Option<Spread>,
    /// Indices into [`STRUCTURES`] with their weights.
    pub structures: &'static [(u16, i32)],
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
}

/// How a spread's frequency is rolled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reduction {
    /// Unchecked against vanilla, so only baked where the frequency is one.
    Default,
    /// Seeded from the chunk and a fixed salt: buried treasure's.
    Salted,
}

include!(concat!(env!("OUT_DIR"), "/sets.rs"));
