//! The structures this crate builds: the pieces each starts with, and how
//! each piece is placed.

use glowberry_features::{
    decoration::Heightmap,
    random::{CarverRandom, FeatureRandom},
};

use crate::{
    World,
    definition::Kind,
    placement::Terrain,
    start::{Bounds, Built, Facing, Piece, PieceKind, Placed},
    template::known,
    transform::Rotation,
};

pub mod built;
pub(crate) mod end_city;
pub mod fortress;
pub mod igloo;
pub mod jigsaw;
mod mansion;
pub mod mineshaft;
pub mod monument;
pub mod nether_fossil;
pub(crate) use mansion::foundation as mansion_foundation;
pub mod ocean_ruin;
pub mod pyramid;
pub mod ruined_portal;
pub mod shipwreck;
pub mod stronghold;
pub mod temple;
pub mod treasure;

/// A structure's pieces, and the block whose biome decides whether it may
/// start at all.
pub struct Begun {
    pub reference: [i32; 3],
    pub pieces: Vec<Piece>,
}

/// The height templates are laid out at before placement finds the ground.
pub const LAYOUT_Y: i32 = 90;

/// Places the part of a piece inside `clip`, the chunk being decorated,
/// updating what the piece remembers. `base` is the bottom of the
/// structure's first piece.
pub fn place(
    piece: &mut Piece,
    world: &mut impl World,
    random: &mut FeatureRandom,
    clip: &Bounds,
    base: i32,
) {
    match &mut piece.kind {
        PieceKind::Igloo(placed) => piece.bounds = igloo::place(world, random, placed, clip),
        PieceKind::SwampHut { built, witch, cat } => {
            built::swamp_hut(world, clip, &mut piece.bounds, built, witch, cat);
        }
        PieceKind::BuriedTreasure => treasure::place(world, random, &mut piece.bounds, clip),
        PieceKind::DesertPyramid { built, chests } => {
            pyramid::place(world, random, clip, &mut piece.bounds, built, chests);
        }
        PieceKind::JungleTemple {
            built,
            main_chest,
            hidden_chest,
            traps,
        } => {
            let placed = temple::Placed {
                main_chest,
                hidden_chest,
                traps,
            };
            temple::place(world, random, clip, &mut piece.bounds, built, placed);
        }
        PieceKind::Shipwreck {
            placed,
            beached,
            settled,
        } => {
            let bounds = &mut piece.bounds;
            shipwreck::place(world, random, clip, bounds, placed, *beached, settled);
        }
        PieceKind::OceanRuin {
            placed,
            warm,
            large,
            integrity,
        } => {
            let kind = (*warm, *large, *integrity);
            ocean_ruin::place(world, random, clip, &mut piece.bounds, placed, kind);
        }
        PieceKind::RuinedPortal {
            placed,
            mirror,
            ground,
            look,
        } => {
            let turned = (&*placed, *mirror);
            ruined_portal::place(world, random, clip, &piece.bounds, turned, *ground, look);
        }
        PieceKind::Jigsaw(layout) => jigsaw::place(layout, world, random, clip, base, false),
        PieceKind::Stronghold(layout) => {
            stronghold::place(layout, world, random, clip, piece.bounds)
        }
        PieceKind::Fortress(layout) => fortress::place(layout, world, random, clip, piece.bounds),
        PieceKind::Mineshaft(layout) => mineshaft::place(layout, world, random, clip, piece.bounds),
        PieceKind::Monument(facing) => monument::place(world, random, clip, piece.bounds, *facing),
        PieceKind::EndCity {
            placed, overwrite, ..
        } => end_city::place(world, random, clip, placed, *overwrite),
        PieceKind::Mansion { placed, mirror } => {
            mansion::place(world, random, clip, placed, *mirror)
        }
        PieceKind::NetherFossil(placed) => {
            nether_fossil::place(world, random, placed, &piece.bounds, clip)
        }
    }
}

/// The middle of a chunk, at the ground the terrain estimates there.
fn middle(terrain: &impl Terrain, chunk: (i32, i32), heightmap: Heightmap) -> [i32; 3] {
    let (x, z) = (chunk.0 * 16 + 8, chunk.1 * 16 + 8);
    [x, terrain.height(heightmap, x, z), z]
}

/// Works out a structure's pieces from its start's random draws, or `None`
/// if the ground rules it out.
pub fn begin(
    kind: &Kind,
    terrain: &impl Terrain,
    random: &mut CarverRandom,
    chunk: (i32, i32),
    seed: i64,
    allows: impl FnOnce([i32; 3]) -> bool,
) -> Option<Begun> {
    begin_for_biomes(kind, terrain, random, chunk, seed, None, allows)
}

pub(crate) fn begin_for_biomes(
    kind: &Kind,
    terrain: &impl Terrain,
    random: &mut CarverRandom,
    chunk: (i32, i32),
    seed: i64,
    biomes: Option<glowberry_data::TagKey>,
    allows: impl FnOnce([i32; 3]) -> bool,
) -> Option<Begun> {
    let corner = [chunk.0 * 16, LAYOUT_Y, chunk.1 * 16];
    let column_possible = |x: i32, z: i32| {
        biomes.is_none_or(|tag| terrain.column_may_have_biome(x >> 2, z >> 2, tag))
    };
    let begun = match *kind {
        Kind::Igloo => {
            if !column_possible(corner[0] + 8, corner[2] + 8) {
                return None;
            }
            Begun {
                reference: middle(terrain, chunk, Heightmap::WorldSurfaceWg),
                pieces: igloo::pieces(random, corner),
            }
        }
        Kind::Shipwreck { beached } => {
            if !column_possible(corner[0] + 8, corner[2] + 8) {
                return None;
            }
            Begun {
                reference: middle(
                    terrain,
                    chunk,
                    if beached {
                        Heightmap::WorldSurfaceWg
                    } else {
                        Heightmap::OceanFloorWg
                    },
                ),
                pieces: vec![shipwreck::piece(random, corner, beached)],
            }
        }
        Kind::OceanRuin {
            warm,
            large,
            cluster,
        } => {
            if !column_possible(corner[0] + 8, corner[2] + 8) {
                return None;
            }
            Begun {
                reference: middle(terrain, chunk, Heightmap::OceanFloorWg),
                pieces: ocean_ruin::pieces(random, corner, warm, large, cluster),
            }
        }
        Kind::SwampHut => {
            if !column_possible(corner[0] + 8, corner[2] + 8) {
                return None;
            }
            let built = built(random, [7, 7, 9]);
            Begun {
                reference: middle(terrain, chunk, Heightmap::WorldSurfaceWg),
                pieces: vec![Piece {
                    bounds: footprint(corner, built),
                    kind: PieceKind::SwampHut {
                        built,
                        witch: false,
                        cat: false,
                    },
                }],
            }
        }
        Kind::DesertPyramid => {
            if !column_possible(corner[0] + 8, corner[2] + 8) {
                return None;
            }
            let built = built(random, [21, 15, 21]);
            let reference = middle(terrain, chunk, Heightmap::WorldSurfaceWg);
            if !allows(reference) {
                return None;
            }
            stands_dry(terrain, corner, built)?;
            return Some(Begun {
                reference,
                pieces: vec![Piece {
                    bounds: footprint(corner, built),
                    kind: PieceKind::DesertPyramid {
                        built,
                        chests: [false; 4],
                    },
                }],
            });
        }
        Kind::JungleTemple => {
            if !column_possible(corner[0] + 8, corner[2] + 8) {
                return None;
            }
            let built = built(random, [12, 10, 15]);
            let reference = middle(terrain, chunk, Heightmap::WorldSurfaceWg);
            if !allows(reference) {
                return None;
            }
            stands_dry(terrain, corner, built)?;
            return Some(Begun {
                reference,
                pieces: vec![Piece {
                    bounds: footprint(corner, built),
                    kind: PieceKind::JungleTemple {
                        built,
                        main_chest: false,
                        hidden_chest: false,
                        traps: [false; 2],
                    },
                }],
            });
        }
        Kind::BuriedTreasure => {
            let spot = [corner[0] + 9, LAYOUT_Y, corner[2] + 9];
            if !column_possible(spot[0], spot[2]) {
                return None;
            }
            Begun {
                reference: [
                    spot[0],
                    terrain.height(Heightmap::OceanFloorWg, spot[0], spot[2]),
                    spot[2],
                ],
                pieces: vec![Piece {
                    bounds: Bounds::spanning(spot, spot),
                    kind: PieceKind::BuriedTreasure,
                }],
            }
        }
        Kind::RuinedPortal { setups } => {
            if !column_possible(corner[0], corner[2]) {
                return None;
            }
            // Only /place reads flat layers from below the generation range.
            let bottom = if biomes.is_none() {
                terrain.column_bottom()
            } else {
                terrain.min_y()
            };
            ruined_portal::begin(terrain, random, corner, setups, bottom)
        }
        Kind::Jigsaw(settings) => {
            return jigsaw::begin(terrain, random, corner, seed, settings, biomes, allows);
        }
        Kind::Stronghold => return stronghold::begin(terrain, corner, seed, allows),
        Kind::Fortress => fortress::begin(random, corner),
        Kind::Mineshaft { mesa } => mineshaft::begin(terrain, random, corner, mesa),
        Kind::Monument => {
            if !column_possible(corner[0] + 8, corner[2] + 8) {
                return None;
            }
            monument::begin(terrain, random, corner)?
        }
        Kind::Mansion | Kind::EndCity => {
            if !column_possible(corner[0] + 7, corner[2] + 7) {
                return None;
            }
            let (reference, rotation) = ground(terrain, random, corner)?;
            if !allows(reference) {
                return None;
            }
            let pieces = match kind {
                Kind::EndCity => end_city::build(reference, rotation, random)?,
                _ => mansion::build(reference, rotation, random),
            };
            return Some(Begun { reference, pieces });
        }
        Kind::NetherFossil { lowest, below_top } => {
            nether_fossil::begin(terrain, random, corner, lowest, below_top)?
        }
        Kind::Unsupported => return None,
    };
    allows(begun.reference).then_some(begun)
}

/// Pyramids and temples only start where the terrain's estimate is above
/// sea level at four corners: the chunk's own, and those one width and one
/// depth on from it, whichever way the piece faces. Starts over 1,280 chunks
/// square of four seeds settled which corners: the box's own far corners,
/// turned or not, each let a start through that vanilla refused.
fn stands_dry(terrain: &impl Terrain, corner: [i32; 3], built: Built) -> Option<()> {
    let [width, _, depth] = built.size;
    [[0, 0], [width, 0], [0, depth], [width, depth]]
        .iter()
        .all(|&[x, z]| {
            terrain.height(Heightmap::WorldSurfaceWg, corner[0] + x, corner[2] + z)
                > terrain.sea_level()
        })
        .then_some(())
}

/// A block-built piece's first draw: the way it faces.
fn built(random: &mut CarverRandom, size: [i32; 3]) -> Built {
    Built {
        facing: Facing::DRAWN[random.below(4) as usize],
        size,
        ground: None,
    }
}

/// The box a block-built piece is laid out in: from the chunk's corner at
/// y 64, its width along x unless it faces east or west.
fn footprint(corner: [i32; 3], built: Built) -> Bounds {
    let [width, height, depth] = built.size;
    let (x, z) = if built.facing.sideways() {
        (depth, width)
    } else {
        (width, depth)
    };
    let min = [corner[0], 64, corner[2]];
    Bounds::spanning(min, [min[0] + x - 1, 64 + height - 1, min[2] + z - 1])
}

/// A template piece's placement and box.
fn placed(name: &str, rotation: Rotation, origin: [i32; 3], pivot: [i32; 2]) -> (Placed, Bounds) {
    let template = known(name);
    (
        Placed {
            template,
            rotation,
            origin,
        },
        template.get().bounds(origin, rotation, pivot),
    )
}

/// Mansions and End cities rest on the lowest of four rotated corners.
fn ground(
    terrain: &impl Terrain,
    random: &mut CarverRandom,
    [x, _, z]: [i32; 3],
) -> Option<([i32; 3], Rotation)> {
    let rotation = Rotation::ALL[random.below(4) as usize];
    let [dx, dz] = rotation.turn([5, 5], [0; 2]);
    let (x, z) = (x + 7, z + 7);
    let y = [[0, 0], [0, dz], [dx, 0], [dx, dz]]
        .into_iter()
        .map(|[dx, dz]| terrain.height(Heightmap::WorldSurfaceWg, x + dx, z + dz) - 1)
        .min()?;
    if y < 60 {
        return None;
    }
    let reference = [x, y, z];
    Some((reference, rotation))
}
