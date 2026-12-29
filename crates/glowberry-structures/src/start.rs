//! A structure's start: the pieces it is made of, each with the box it
//! fills, as worked out before any of it is placed.
//!
//! A start is small: a structure index, a chunk and a short list of pieces
//! that name static templates. It is saved as vanilla saves it, in the
//! `structures.starts` of the chunk it starts in, so either server can go
//! on with a world the other began. The key names and piece ids here are
//! the ones `tools/structure-probe starts` printed.

use glowberry_features::random::FeatureRandom;
use glowberry_nbt::{Compound, Tag};

use crate::{
    World, bake,
    definition::{Kind, PortalGround},
    pieces::{
        self,
        fortress::FortPiece,
        jigsaw::JigsawPiece,
        mineshaft::{MinePiece, SpawnerSpots},
        stronghold::HoldPiece,
    },
    template::{self, TemplateId},
    transform::{Mirror, Rotation},
};

/// A box of blocks, both corners included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub min: [i32; 3],
    pub max: [i32; 3],
}

impl Bounds {
    /// The box holding both corners, in any order.
    pub fn spanning(a: [i32; 3], b: [i32; 3]) -> Self {
        Self {
            min: std::array::from_fn(|i| a[i].min(b[i])),
            max: std::array::from_fn(|i| a[i].max(b[i])),
        }
    }

    /// A chunk's whole column.
    pub fn of_chunk((x, z): (i32, i32)) -> Self {
        Self {
            min: [x * 16, i32::MIN, z * 16],
            max: [x * 16 + 15, i32::MAX, z * 16 + 15],
        }
    }

    pub fn touches(&self, other: &Self) -> bool {
        (0..3).all(|i| self.min[i] <= other.max[i] && other.min[i] <= self.max[i])
    }

    pub fn contains(&self, pos: [i32; 3]) -> bool {
        (0..3).all(|i| self.min[i] <= pos[i] && pos[i] <= self.max[i])
    }

    pub fn raised(mut self, by: i32) -> Self {
        self.min[1] += by;
        self.max[1] += by;
        self
    }

    pub fn moved(self, by: [i32; 3]) -> Self {
        Self {
            min: std::array::from_fn(|i| self.min[i] + by[i]),
            max: std::array::from_fn(|i| self.max[i] + by[i]),
        }
    }

    pub fn joined(self, other: Self) -> Self {
        Self {
            min: std::array::from_fn(|i| self.min[i].min(other.min[i])),
            max: std::array::from_fn(|i| self.max[i].max(other.max[i])),
        }
    }

    pub fn size(&self) -> [i32; 3] {
        std::array::from_fn(|i| self.max[i] - self.min[i] + 1)
    }

    pub(crate) fn expanded(self, distance: i32) -> Self {
        Self {
            min: self.min.map(|edge| edge.saturating_sub(distance)),
            max: self.max.map(|edge| edge.saturating_add(distance)),
        }
    }

    pub fn nbt(&self) -> Tag {
        Tag::int_array(vec![
            self.min[0],
            self.min[1],
            self.min[2],
            self.max[0],
            self.max[1],
            self.max[2],
        ])
    }

    /// Reads a saved piece's bounds without decoding the rest of the piece.
    pub fn from_nbt(tag: &Compound) -> Option<Self> {
        let &[x1, y1, z1, x2, y2, z2] = tag.get("BB")?.as_int_array()? else {
            return None;
        };
        if x1 > x2 || y1 > y2 || z1 > z2 {
            return None;
        }
        Some(Self {
            min: [x1, y1, z1],
            max: [x2, y2, z2],
        })
    }
}

/// The way a built piece faces, numbered as the saved `O`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Facing {
    South,
    West,
    North,
    East,
}

impl Facing {
    /// The order a start draws one in.
    pub const DRAWN: [Self; 4] = [Self::North, Self::East, Self::South, Self::West];

    pub(crate) fn from_saved(number: i32) -> Option<Self> {
        [Self::South, Self::West, Self::North, Self::East]
            .get(usize::try_from(number).ok()?)
            .copied()
    }

    /// Whether the piece's width runs along z rather than x.
    pub fn sideways(self) -> bool {
        matches!(self, Self::West | Self::East)
    }
}

/// A placed template: which one, turned how, with its first block where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed {
    pub template: TemplateId,
    pub rotation: Rotation,
    pub origin: [i32; 3],
}

/// One part of a structure.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub bounds: Bounds,
    pub kind: PieceKind,
}

/// What a piece is and what it has to remember between the chunks it is
/// placed in. A jigsaw piece would be one more of these.
#[derive(Clone, Debug, PartialEq)]
pub enum PieceKind {
    Igloo(Placed),
    Shipwreck {
        placed: Placed,
        beached: bool,
        /// Whether placement has already moved it to the ground.
        settled: bool,
    },
    OceanRuin {
        placed: Placed,
        warm: bool,
        large: bool,
        /// The share of its blocks that survive.
        integrity: f32,
    },
    SwampHut {
        built: Built,
        witch: bool,
        cat: bool,
    },
    DesertPyramid {
        built: Built,
        chests: [bool; 4],
    },
    JungleTemple {
        built: Built,
        main_chest: bool,
        hidden_chest: bool,
        traps: [bool; 2],
    },
    BuriedTreasure,
    RuinedPortal {
        placed: Placed,
        mirror: Mirror,
        ground: PortalGround,
        look: PortalLook,
    },
    Jigsaw(JigsawPiece),
    Stronghold(HoldPiece),
    Fortress(FortPiece),
    Mineshaft(MinePiece),
    Monument(Facing),
    Mansion {
        placed: Placed,
        mirror: Mirror,
    },
    EndCity {
        placed: Placed,
        overwrite: bool,
        group: i32,
    },
    NetherFossil(Placed),
}

/// How a ruined portal has aged, as its start decided.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PortalLook {
    pub air_pocket: bool,
    pub cold: bool,
    pub mossiness: f32,
    pub overgrown: bool,
    pub vines: bool,
    pub blackstone: bool,
}

/// What every piece built block by block keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Built {
    pub facing: Facing,
    /// Width, height and depth before facing turns them.
    pub size: [i32; 3],
    /// The ground level it settled on, once a chunk of it has been placed.
    pub ground: Option<i32>,
}

impl Built {
    /// Whether the piece has found its ground. Vanilla saves -1 for "not
    /// yet" and takes any level below zero the same way: a pyramid probed
    /// over a pit down to y -3 settled again in its next chunk.
    pub fn settled(&self) -> bool {
        self.ground.is_some_and(|ground| ground >= 0)
    }

    fn write(&self, tag: Compound) -> Compound {
        tag.with("O", self.facing as i32)
            .with("Width", self.size[0])
            .with("Height", self.size[1])
            .with("Depth", self.size[2])
            .with("HPos", self.ground.unwrap_or(-1))
    }

    fn read(tag: &Compound) -> Option<Self> {
        Some(Self {
            facing: Facing::from_saved(tag.int("O")?)?,
            size: [tag.int("Width")?, tag.int("Height")?, tag.int("Depth")?],
            ground: Some(tag.int("HPos")?).filter(|&ground| ground != -1),
        })
    }
}

impl Placed {
    fn write(&self, tag: Compound) -> Compound {
        tag.with("O", Facing::North as i32)
            .with("Template", self.template.name())
            .with("Rot", self.rotation.name())
            .with("TPX", self.origin[0])
            .with("TPY", self.origin[1])
            .with("TPZ", self.origin[2])
    }

    fn read(tag: &Compound) -> Option<Self> {
        Some(Self {
            template: template::find(tag.str("Template")?)?,
            rotation: Rotation::from_name(tag.str("Rot")?)?,
            origin: [tag.int("TPX")?, tag.int("TPY")?, tag.int("TPZ")?],
        })
    }
}

impl Piece {
    /// The piece as vanilla saves it.
    pub fn nbt(&self) -> Compound {
        let tag = Compound::new()
            .with("BB", self.bounds.nbt())
            .with("GD", 0i32);
        match &self.kind {
            PieceKind::Jigsaw(piece) => piece.nbt(tag),
            PieceKind::Stronghold(piece) => piece.nbt(tag),
            PieceKind::Fortress(piece) => piece.nbt(tag),
            PieceKind::Mineshaft(piece) => piece.nbt(tag),
            PieceKind::Monument(face) => tag.with("id", "minecraft:omb").with("O", *face as i32),
            PieceKind::EndCity {
                placed,
                overwrite,
                group,
            } => placed
                .write(tag)
                .with(
                    "Template",
                    placed
                        .template
                        .name()
                        .trim_start_matches("minecraft:end_city/"),
                )
                .with("OW", *overwrite)
                .with("GD", *group)
                .with("id", "minecraft:ecp"),
            PieceKind::Mansion { placed, mirror } => placed
                .write(tag)
                .with(
                    "Template",
                    placed
                        .template
                        .name()
                        .trim_start_matches("minecraft:woodland_mansion/"),
                )
                .with("Mi", mirror.name())
                .with("id", "minecraft:wmp"),
            PieceKind::Igloo(placed) => placed.write(tag).with("id", "minecraft:iglu"),
            PieceKind::NetherFossil(placed) => placed.write(tag).with("id", "minecraft:nefos"),
            PieceKind::Shipwreck {
                placed,
                beached,
                settled,
            } => placed
                .write(tag)
                .with("isBeached", *beached)
                .with("height_adjusted", *settled)
                .with("id", "minecraft:shipwreck"),
            PieceKind::OceanRuin {
                placed,
                warm,
                large,
                integrity,
            } => placed
                .write(tag)
                .with("BiomeType", if *warm { "WARM" } else { "COLD" })
                .with("IsLarge", *large)
                .with("Integrity", *integrity)
                .with("id", "minecraft:orp"),
            PieceKind::SwampHut { built, witch, cat } => built
                .write(tag)
                .with("Witch", *witch)
                .with("Cat", *cat)
                .with("id", "minecraft:tesh"),
            PieceKind::DesertPyramid { built, chests } => {
                let mut tag = built.write(tag).with("id", "minecraft:tedp");
                for (index, placed) in chests.iter().enumerate() {
                    tag.insert(format!("hasPlacedChest{index}"), *placed);
                }
                tag
            }
            PieceKind::JungleTemple {
                built,
                main_chest,
                hidden_chest,
                traps,
            } => built
                .write(tag)
                .with("placedMainChest", *main_chest)
                .with("placedHiddenChest", *hidden_chest)
                .with("placedTrap1", traps[0])
                .with("placedTrap2", traps[1])
                .with("id", "minecraft:tejp"),
            PieceKind::BuriedTreasure => tag.with("O", -1i32).with("id", "minecraft:btp"),
            PieceKind::RuinedPortal {
                placed,
                mirror,
                ground,
                look,
            } => tag
                .with("O", Facing::North as i32)
                .with("Template", placed.template.name())
                .with("Rotation", placed.rotation.name())
                .with("Mirror", mirror.name())
                .with("VerticalPlacement", ground.name())
                .with("TPX", placed.origin[0])
                .with("TPY", placed.origin[1])
                .with("TPZ", placed.origin[2])
                .with(
                    "Properties",
                    Compound::new()
                        .with("air_pocket", look.air_pocket)
                        .with("cold", look.cold)
                        .with("mossiness", look.mossiness)
                        .with("overgrown", look.overgrown)
                        .with("vines", look.vines)
                        .with("replace_with_blackstone", look.blackstone),
                )
                .with("id", "minecraft:rupo"),
        }
    }

    /// Reads a saved piece back, or `None` for one this crate doesn't build.
    pub fn from_nbt(tag: &Compound) -> Option<Self> {
        let bounds = Bounds::from_nbt(tag)?;
        let flag = |key: &str| tag.bool(key);
        let kind = match tag.str("id")? {
            "minecraft:jigsaw" => PieceKind::Jigsaw(JigsawPiece::read(tag)?),
            "minecraft:iglu" => PieceKind::Igloo(Placed::read(tag)?),
            "minecraft:nefos" => PieceKind::NetherFossil(Placed::read(tag)?),
            "minecraft:shipwreck" => PieceKind::Shipwreck {
                placed: Placed::read(tag)?,
                beached: flag("isBeached")?,
                settled: flag("height_adjusted")?,
            },
            "minecraft:orp" => PieceKind::OceanRuin {
                placed: Placed::read(tag)?,
                warm: tag.str("BiomeType")? == "WARM",
                large: flag("IsLarge")?,
                integrity: tag.float("Integrity")?,
            },
            "minecraft:tesh" => PieceKind::SwampHut {
                built: Built::read(tag)?,
                witch: flag("Witch")?,
                cat: flag("Cat")?,
            },
            "minecraft:tedp" => PieceKind::DesertPyramid {
                built: Built::read(tag)?,
                chests: [
                    flag("hasPlacedChest0")?,
                    flag("hasPlacedChest1")?,
                    flag("hasPlacedChest2")?,
                    flag("hasPlacedChest3")?,
                ],
            },
            "minecraft:tejp" => PieceKind::JungleTemple {
                built: Built::read(tag)?,
                main_chest: flag("placedMainChest")?,
                hidden_chest: flag("placedHiddenChest")?,
                traps: [flag("placedTrap1")?, flag("placedTrap2")?],
            },
            "minecraft:btp" => PieceKind::BuriedTreasure,
            "minecraft:rupo" => {
                let properties = tag.compound("Properties")?;
                let name = tag.str("VerticalPlacement")?;
                PieceKind::RuinedPortal {
                    placed: Placed {
                        template: template::find(tag.str("Template")?)?,
                        rotation: Rotation::from_name(tag.str("Rotation")?)?,
                        origin: [tag.int("TPX")?, tag.int("TPY")?, tag.int("TPZ")?],
                    },
                    mirror: Mirror::from_name(tag.str("Mirror")?)?,
                    ground: PortalGround::ALL
                        .into_iter()
                        .find(|ground| ground.name() == name)?,
                    look: PortalLook {
                        air_pocket: properties.bool("air_pocket")?,
                        cold: properties.bool("cold")?,
                        mossiness: properties.float("mossiness")?,
                        overgrown: properties.bool("overgrown")?,
                        vines: properties.bool("vines")?,
                        blackstone: properties.bool("replace_with_blackstone")?,
                    },
                }
            }
            "minecraft:omb" => PieceKind::Monument(Facing::from_saved(tag.int("O")?)?),
            "minecraft:ecp" => {
                let name = tag.str("Template")?;
                let origin = [tag.int("TPX")?, tag.int("TPY")?, tag.int("TPZ")?];
                if name.len() > 64 || origin.iter().any(|coord| coord.unsigned_abs() > 34_000_000) {
                    return None;
                }
                let template = template::find(&format!("minecraft:end_city/{name}"))?;
                let rotation = Rotation::from_name(tag.str("Rot")?)?;
                if template.get().bounds(origin, rotation, [0; 2]) != bounds {
                    return None;
                }
                PieceKind::EndCity {
                    placed: Placed {
                        template,
                        origin,
                        rotation,
                    },
                    group: tag.int("GD")?,
                    overwrite: tag.bool("OW")?,
                }
            }
            "minecraft:wmp" => PieceKind::Mansion {
                placed: Placed {
                    template: template::find(&format!(
                        "minecraft:woodland_mansion/{}",
                        tag.str("Template")?
                    ))?,
                    rotation: Rotation::from_name(tag.str("Rot")?)?,
                    origin: [tag.int("TPX")?, tag.int("TPY")?, tag.int("TPZ")?],
                },
                mirror: Mirror::from_name(tag.str("Mi")?)?,
            },
            id if id.starts_with("minecraft:ms") => PieceKind::Mineshaft(MinePiece::read(id, tag)?),
            id if id.starts_with("minecraft:ne") => PieceKind::Fortress(FortPiece::read(id, tag)?),
            id => PieceKind::Stronghold(HoldPiece::read(id, tag)?),
        };
        Some(Self { bounds, kind })
    }
}

/// A structure that begins in one chunk, with all its pieces.
#[derive(Clone, Debug, PartialEq)]
pub struct Start {
    /// An index into the structure registry.
    pub structure: u16,
    pub chunk: (i32, i32),
    pub pieces: Vec<Piece>,
}

/// As [`Start::place`], for the pieces alone.
pub fn place_pieces(
    pieces: &mut [Piece],
    world: &mut impl World,
    random: &mut FeatureRandom,
    clip: &Bounds,
) {
    let base = pieces[0].bounds.min[1];
    for piece in &mut *pieces {
        if piece.bounds.touches(clip) {
            pieces::place(piece, world, random, clip, base);
        }
    }
    if matches!(pieces[0].kind, PieceKind::Mansion { .. }) {
        pieces::mansion_foundation(world, clip, bounds(pieces), pieces);
    }
}

/// Places what [`Plan::Jigsaw`] laid out in one go. `keep` leaves the
/// pieces' jigsaw blocks standing with their data.
///
/// [`Plan::Jigsaw`]: crate::command::Plan::Jigsaw
pub fn place_jigsaws(
    pieces: &[Piece],
    world: &mut impl World,
    random: &mut FeatureRandom,
    clip: &Bounds,
    keep: bool,
) {
    let base = pieces[0].bounds.min[1];
    for piece in pieces {
        let PieceKind::Jigsaw(layout) = &piece.kind else {
            unreachable!("only jigsaw pieces are laid out from a pool");
        };
        pieces::jigsaw::place(layout, world, random, clip, base, keep);
    }
}

/// The box around every piece. There is always one.
pub fn bounds(pieces: &[Piece]) -> Bounds {
    pieces
        .iter()
        .map(|piece| piece.bounds)
        .reduce(Bounds::joined)
        .expect("a start has pieces")
}

/// How far the features among these pieces can reach. Their own bounds are
/// one block, and a tree at the edge writes past the box around every piece.
///
/// A ruined portal spreads netherrack past its box too, but in vanilla that
/// stops at a chunk nobody has loaded.
pub fn overhangs(pieces: &[Piece]) -> impl Iterator<Item = Bounds> {
    pieces.iter().filter_map(|piece| match &piece.kind {
        PieceKind::Jigsaw(layout) => layout.overhang(),
        _ => None,
    })
}

impl Start {
    pub fn id(&self) -> &'static str {
        bake::structure(usize::from(self.structure)).id()
    }

    /// The decoration step its pieces are placed in.
    pub fn step(&self) -> usize {
        bake::structure(usize::from(self.structure)).step()
    }

    /// The flags its pieces have still to change, each with the value it
    /// takes and the chunk that changes it. A distant room's chunk can
    /// finish after the start chunk was saved.
    pub fn pending_flags(&self) -> impl Iterator<Item = (usize, &'static str, bool, (i32, i32))> {
        self.pieces.iter().enumerate().filter_map(|(index, piece)| {
            let (flag, value, chunk) = match &piece.kind {
                PieceKind::Stronghold(room) => {
                    let (flag, chunk) = room.pending_flag(piece.bounds)?;
                    (flag, true, chunk)
                }
                PieceKind::Fortress(part) => part.pending_flag(piece.bounds)?,
                _ => return None,
            };
            Some((index, flag, value, chunk))
        })
    }

    pub fn pending_mineshaft_spawners(&self) -> impl Iterator<Item = (usize, SpawnerSpots)> {
        self.pieces.iter().enumerate().filter_map(|(index, piece)| {
            let PieceKind::Mineshaft(tunnel) = &piece.kind else {
                return None;
            };
            Some((index, tunnel.pending_spawner(piece.bounds)?))
        })
    }

    // The image uses full ids for binary search. Vanilla orders generation
    // registries by path first. Only mixed namespaces can need a permutation.
    fn ranks() -> Option<&'static [(u16, usize)]> {
        type Ranks = Box<[(u16, usize)]>;
        static RANKS: std::sync::OnceLock<Option<Ranks>> = std::sync::OnceLock::new();
        RANKS
            .get_or_init(|| {
                if bake::structures()
                    .map(|s| crate::registry_key(s.id()))
                    .is_sorted()
                {
                    return None;
                }
                let mut sorted: Vec<_> = bake::structures().enumerate().collect();
                sorted.sort_unstable_by_key(|(_, s)| crate::registry_key(s.id()));
                let mut ranks = vec![(0, 0); sorted.len()];
                let mut steps = [0; 11];
                for (rank, (index, definition)) in sorted.into_iter().enumerate() {
                    let next = &mut steps[definition.step()];
                    ranks[index] = (rank as u16, *next);
                    *next += 1;
                }
                Some(ranks.into_boxed_slice())
            })
            .as_deref()
    }

    pub(crate) fn rank(&self) -> u16 {
        Self::ranks().map_or(self.structure, |ranks| ranks[usize::from(self.structure)].0)
    }

    /// Where the structure comes among those of its step, which seeds its
    /// placement in a chunk.
    pub fn order(&self) -> usize {
        if let Some(ranks) = Self::ranks() {
            return ranks[usize::from(self.structure)].1;
        }
        let step = self.step();
        bake::structures()
            .take(usize::from(self.structure))
            .filter(|other| other.step() == step)
            .count()
    }

    /// The box around every piece. A start always has a piece.
    pub fn bounds(&self) -> Bounds {
        Self::adjusted_bounds(usize::from(self.structure), bounds(&self.pieces))
    }

    fn adjusted_bounds(structure: usize, bounds: Bounds) -> Bounds {
        if bake::structure(structure).kind().adjusts_terrain() {
            bounds.expanded(12)
        } else {
            bounds
        }
    }

    pub(crate) fn add_density(
        &self,
        chunk: Bounds,
        density: &mut glowberry_terrain::StructureDensity,
    ) {
        match bake::structure(usize::from(self.structure)).kind() {
            Kind::Jigsaw(settings) => {
                let Some(adjustment) = settings.adjustment else {
                    return;
                };
                for piece in &self.pieces {
                    if let PieceKind::Jigsaw(layout) = &piece.kind {
                        layout.add_density(piece.bounds, chunk, adjustment, density);
                    }
                }
            }
            kind @ (Kind::Stronghold | Kind::NetherFossil { .. }) => {
                let adjustment = if matches!(kind, Kind::Stronghold) {
                    glowberry_terrain::Adjustment::Bury
                } else {
                    glowberry_terrain::Adjustment::Thin
                };
                for piece in &self.pieces {
                    let bounds = piece.bounds;
                    if bounds.expanded(12).touches(&chunk) {
                        density.add_piece(bounds.min, bounds.max, bounds.min[1], adjustment);
                    }
                }
            }
            _ => {}
        }
    }

    /// Places every piece that reaches into `clip`, the chunk being
    /// decorated, in order and from one random, as vanilla does.
    pub fn place(&mut self, world: &mut impl World, random: &mut FeatureRandom, clip: &Bounds) {
        place_pieces(&mut self.pieces, world, random, clip);
    }

    /// The start as vanilla saves it under its structure's id.
    pub fn nbt(&self) -> Compound {
        let children: Vec<Tag> = self
            .pieces
            .iter()
            .map(|piece| Tag::compound(piece.nbt()))
            .collect();
        Compound::new()
            .with("ChunkX", self.chunk.0)
            .with("ChunkZ", self.chunk.1)
            .with("references", 0i32)
            .with("Children", Tag::list(children))
    }

    fn children<'a>(id: &str, tag: &'a Compound) -> Option<(usize, &'a [Tag])> {
        // Older starts repeat the id inside the record, including the INVALID sentinel.
        if tag.str("id").is_some_and(|saved| saved != id) {
            return None;
        }
        let structure = bake::find_structure(id)?;
        let children = tag.list("Children")?;
        if matches!(bake::structure(structure).kind(), Kind::EndCity)
            && (children.len() > pieces::end_city::LIMIT
                || children.iter().any(|child| {
                    child.as_compound().and_then(|piece| piece.str("id")) != Some("minecraft:ecp")
                }))
        {
            return None;
        }
        Some((structure, children))
    }

    /// Read the overlay boxes in piece order without loading templates or placement data.
    pub fn saved_bounds<T>(
        id: &str,
        tag: &Compound,
        map: impl Fn(Bounds) -> T,
    ) -> Option<(Bounds, Vec<T>)> {
        let (structure, children) = Self::children(id, tag)?;
        tag.int("ChunkX")?;
        tag.int("ChunkZ")?;
        let mut boxes = children
            .iter()
            .map(|child| Bounds::from_nbt(child.as_compound()?));
        let mut bounds = boxes.next()??;
        // Grow only as boxes pass validation. A malformed list can be very long.
        let mut pieces = Vec::new();
        pieces.push(map(bounds));
        for piece in boxes {
            let piece = piece?;
            bounds = bounds.joined(piece);
            pieces.push(map(piece));
        }
        Some((Self::adjusted_bounds(structure, bounds), pieces))
    }

    /// Reads a saved start back, or `None` if this crate can't place it:
    /// an unknown structure, or any piece it doesn't build.
    pub fn from_nbt(id: &str, tag: &Compound) -> Option<Self> {
        let (structure, children) = Self::children(id, tag)?;
        let pieces: Option<Vec<Piece>> = children
            .iter()
            .map(|piece| Piece::from_nbt(piece.as_compound()?))
            .collect();
        let pieces = pieces.filter(|pieces| !pieces.is_empty())?;
        Some(Self {
            structure: structure as u16,
            chunk: (tag.int("ChunkX")?, tag.int("ChunkZ")?),
            pieces,
        })
    }
}
