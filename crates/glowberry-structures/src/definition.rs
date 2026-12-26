//! Views of the baked structure registry and structure sets.

use glowberry_bake::{Image, Pod, Str, View, Zeroable};
use glowberry_data::TagKey;

use crate::bake::{self, DefinitionRecord, PortalRecord};

/// The structure registry in decoration order within each step.
pub fn structures() -> impl ExactSizeIterator<Item = Definition> {
    bake::structures()
}

/// One entry of the structure registry.
#[derive(Clone, Copy)]
pub struct Definition(pub(crate) View<DefinitionRecord>);

impl Definition {
    pub fn id(self) -> &'static str {
        self.0.str(self.0.id)
    }

    /// The decoration step its pieces are placed in.
    pub fn step(self) -> usize {
        usize::from(self.0.step)
    }
}

/// The biomes a structure may start in.
#[derive(Debug)]
pub enum Biomes {
    Tag(TagKey),
    List(BiomeList),
}

#[derive(Clone, Copy, Debug)]
pub struct BiomeList(pub(crate) &'static Image, pub(crate) &'static [Str]);

impl BiomeList {
    pub fn names(self) -> impl ExactSizeIterator<Item = &'static str> {
        self.1.iter().map(move |&name| self.0.str(name))
    }
}

/// What a structure is, with its settings. `Unsupported` kinds never start.
#[derive(Clone, Copy, Debug)]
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
        setups: PortalSetups,
    },
    Jigsaw(crate::pieces::jigsaw::Settings),
    Stronghold,
    Fortress,
    Mineshaft {
        mesa: bool,
    },
    Monument,
    Mansion,
    EndCity,
    NetherFossil {
        /// The lowest height a start draws.
        lowest: i32,
        /// How far below the top of the terrain the highest is.
        below_top: i32,
    },
    Unsupported,
}

#[derive(Clone, Copy, Debug)]
pub struct PortalSetups(pub(crate) &'static [PortalRecord]);

/// One way a ruined portal may stand and look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PortalSetup {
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

impl PortalGround {
    pub const ALL: [Self; 6] = [
        Self::Surface,
        Self::PartlyBuried,
        Self::OceanFloor,
        Self::Mountain,
        Self::Underground,
        Self::Nether,
    ];

    /// The name vanilla saves it under.
    pub fn name(self) -> &'static str {
        match self {
            Self::Surface => "on_land_surface",
            Self::PartlyBuried => "partly_buried",
            Self::OceanFloor => "on_ocean_floor",
            Self::Mountain => "in_mountain",
            Self::Underground => "underground",
            Self::Nether => "in_nether",
        }
    }
}

impl Kind {
    /// Whether the terrain is shaped round the structure's pieces before
    /// it is carved, which also widens the structure's box.
    pub fn adjusts_terrain(&self) -> bool {
        match self {
            Kind::Jigsaw(settings) => settings.adjustment.is_some(),
            Kind::Stronghold | Kind::NetherFossil { .. } => true,
            _ => false,
        }
    }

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
                | Kind::RuinedPortal { .. }
                | Kind::Jigsaw(_)
                | Kind::Stronghold
                | Kind::Fortress
                | Kind::Mineshaft { .. }
                | Kind::Monument
                | Kind::EndCity
                | Kind::Mansion
                | Kind::NetherFossil { .. }
        )
    }
}

/// A structure set: structures that share one grid of possible starts.
#[derive(Debug)]
pub struct Set {
    pub id: &'static str,
    /// `None` for placements not worked out yet.
    pub spread: Option<Spread>,
    pub rings: Option<RingSpread>,
    /// The block of the chunk that `/locate` answers with.
    pub offset: [i32; 2],
    /// Indices into the structure registry with their weights.
    pub(crate) structures: &'static [SetMember],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct SetMember {
    pub weight: i32,
    pub structure: u16,
    pub padding: u16,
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
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, bytemuck::CheckedBitPattern)]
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
