//! Mineshaft starts, checked against the piece records and random draws from
//! `tools/structure-probe`. Each fork is laid out before the next one starts.

use glowberry_features::{decoration::Heightmap, random::CarverRandom};
use glowberry_nbt::{Compound, Tag};

use crate::{
    Terrain,
    start::{Bounds, Facing, Piece, PieceKind},
};

use super::Begun;

mod tunnels;
pub(super) use tunnels::place;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Passage {
    Chamber(Box<[Bounds]>),
    Corridor {
        face: Facing,
        segments: u8,
        rails: bool,
        spiders: bool,
        spawner: bool,
    },
    Crossway {
        entrance: Facing,
        upper: bool,
    },
    Stairs(Facing),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MinePiece {
    passage: Passage,
    depth: u8,
    mesa: bool,
}

/// The three spots each beam in a spider corridor can give its spawner.
#[derive(Clone, Copy)]
pub struct SpawnerSpots {
    bounds: Bounds,
    face: Facing,
    segments: u8,
}

impl SpawnerSpots {
    pub fn positions(self) -> impl Iterator<Item = [i32; 3]> {
        (0..i32::from(self.segments)).flat_map(move |segment| {
            (1..=3).map(move |offset| {
                super::built::world_position(self.bounds, self.face, [1, 0, segment * 5 + offset])
            })
        })
    }
}

impl MinePiece {
    pub(crate) fn pending_spawner(&self, bounds: Bounds) -> Option<SpawnerSpots> {
        match self.passage {
            Passage::Corridor {
                face,
                segments,
                spiders: true,
                spawner: false,
                ..
            } => Some(SpawnerSpots {
                bounds,
                face,
                segments,
            }),
            _ => None,
        }
    }

    pub(crate) fn nbt(&self, tag: Compound) -> Compound {
        let tag = tag
            .with("GD", i32::from(self.depth))
            .with("MST", i32::from(self.mesa));
        match &self.passage {
            Passage::Chamber(entrances) => {
                tag.with("id", "minecraft:msroom").with("O", -1i32).with(
                    "Entrances",
                    Tag::list(
                        entrances
                            .iter()
                            .map(|bounds| {
                                let [x, y, z] = bounds.min;
                                let [far_x, top, far_z] = bounds.max;
                                Tag::int_array(vec![x, y, z, far_x, top, far_z])
                            })
                            .collect::<Vec<_>>(),
                    ),
                )
            }
            Passage::Corridor {
                face,
                segments,
                rails,
                spiders,
                spawner,
            } => tag
                .with("id", "minecraft:mscorridor")
                .with("O", *face as i32)
                .with("Num", i32::from(*segments))
                .with("hr", *rails)
                .with("sc", *spiders)
                .with("hps", *spawner),
            Passage::Crossway { entrance, upper } => tag
                .with("id", "minecraft:mscrossing")
                .with("O", -1i32)
                .with("D", *entrance as i8)
                .with("tf", *upper),
            Passage::Stairs(face) => tag.with("id", "minecraft:msstairs").with("O", *face as i32),
        }
    }

    pub(crate) fn read(id: &str, tag: &Compound) -> Option<Self> {
        let passage = match id {
            "minecraft:msroom" => Passage::Chamber(
                tag.list("Entrances")?
                    .iter()
                    .map(|entrance| {
                        let &[x, y, z, far_x, top, far_z] = entrance.as_int_array()? else {
                            return None;
                        };
                        Some(Bounds::spanning([x, y, z], [far_x, top, far_z]))
                    })
                    .collect::<Option<_>>()?,
            ),
            "minecraft:mscorridor" => Passage::Corridor {
                face: Facing::from_saved(tag.int("O")?)?,
                segments: u8::try_from(tag.int("Num")?).ok()?,
                rails: tag.bool("hr")?,
                spiders: tag.bool("sc")?,
                spawner: tag.bool("hps")?,
            },
            "minecraft:mscrossing" => Passage::Crossway {
                entrance: Facing::from_saved(i32::from(tag.get("D")?.as_byte()?))?,
                upper: tag.bool("tf")?,
            },
            "minecraft:msstairs" => Passage::Stairs(Facing::from_saved(tag.int("O")?)?),
            _ => return None,
        };
        Some(Self {
            passage,
            depth: u8::try_from(tag.int("GD")?).ok()?,
            mesa: tag.int("MST")? == 1,
        })
    }
}

#[derive(Clone, Copy)]
struct Entrance {
    at: [i32; 3],
    face: Facing,
}

impl Entrance {
    fn crossway(self, upper: bool) -> Bounds {
        let [x, y, z] = self.at;
        let top = y + if upper { 6 } else { 2 };
        let (x, z) = match self.face {
            Facing::North => (x - 1, z - 4),
            Facing::South => (x - 1, z),
            Facing::West => (x - 4, z - 1),
            Facing::East => (x, z - 1),
        };
        Bounds::spanning([x, y, z], [x + 4, top, z + 4])
    }

    fn narrow(self, distance: i32, drop: i32) -> Bounds {
        let [x, y, z] = self.at;
        let (dx, dz) = if self.face.sideways() {
            (distance - 1, 2)
        } else {
            (2, distance - 1)
        };
        let min_x = if self.face == Facing::West { x - dx } else { x };
        let min_z = if self.face == Facing::North {
            z - dz
        } else {
            z
        };
        Bounds::spanning([min_x, y - drop, min_z], [min_x + dx, y + 2, min_z + dz])
    }
}

struct Layout<'a> {
    pieces: Vec<Piece>,
    random: &'a mut CarverRandom,
    mesa: bool,
}

impl Layout<'_> {
    fn push(&mut self, bounds: Bounds, passage: Passage, depth: u8) {
        let kind = PieceKind::Mineshaft(MinePiece {
            passage,
            depth,
            mesa: self.mesa,
        });
        self.pieces.push(Piece { bounds, kind });
    }

    fn clear(&self, bounds: Bounds) -> bool {
        self.pieces
            .iter()
            .all(|piece| !bounds.touches(&piece.bounds))
    }

    fn grow(&mut self, entry: Entrance, parent_depth: u8) -> Option<Bounds> {
        let [x, _, z] = entry.at;
        let [root_x, _, root_z] = self.pieces[0].bounds.min;
        if parent_depth > 8 || (x - root_x).abs() > 80 || (z - root_z).abs() > 80 {
            return None;
        }
        let depth = parent_depth + 1;
        let chosen = match self.random.below(100) {
            80.. => {
                let upper = self.random.below(4) == 0;
                let bounds = entry.crossway(upper);
                if !self.clear(bounds) {
                    return None;
                }
                self.push(
                    bounds,
                    Passage::Crossway {
                        entrance: entry.face,
                        upper,
                    },
                    depth,
                );
                self.crossway(bounds, entry.face, upper, depth);
                bounds
            }
            70..=79 => {
                let bounds = entry.narrow(9, 5);
                if !self.clear(bounds) {
                    return None;
                }
                self.push(bounds, Passage::Stairs(entry.face), depth);
                self.grow(exit(bounds, entry.face, 0, 0), depth);
                bounds
            }
            _ => {
                let first = 2 + self.random.below(3);
                let (bounds, segments) = (1..=first).rev().find_map(|segments| {
                    let bounds = entry.narrow(segments * 5, 0);
                    self.clear(bounds).then_some((bounds, segments as u8))
                })?;
                let rails = self.random.below(3) == 0;
                let spiders = !rails && self.random.below(23) == 0;
                self.push(
                    bounds,
                    Passage::Corridor {
                        face: entry.face,
                        segments,
                        rails,
                        spiders,
                        spawner: false,
                    },
                    depth,
                );
                self.corridor(bounds, entry.face, depth);
                bounds
            }
        };
        Some(chosen)
    }

    fn crossway(&mut self, bounds: Bounds, face: Facing, upper: bool, depth: u8) {
        use Facing::{East, North, South, West};
        let base = if face.sideways() {
            [North, South, face]
        } else {
            [face, West, East]
        };
        for face in base {
            self.grow(exit(bounds, face, 1, 0), depth);
        }
        if upper {
            for face in [North, West, East, South] {
                if self.random.next_bool() {
                    self.grow(exit(bounds, face, 1, 4), depth);
                }
            }
        }
    }

    fn corridor(&mut self, bounds: Bounds, face: Facing, depth: u8) {
        use Facing::{East, North, South, West};
        let fork = self.random.below(4);
        let rise = self.random.below(3) - 1;
        let side = if face.sideways() {
            [North, South]
        } else {
            [West, East]
        };
        let span = bounds.size();
        let along = if face.sideways() { span[0] } else { span[2] };
        if fork < 2 {
            self.grow(exit(bounds, face, 0, rise), depth);
        } else {
            let offset = if matches!(face, South | East) {
                along - 4
            } else {
                0
            };
            self.grow(exit(bounds, side[(fork - 2) as usize], offset, rise), depth);
        }
        if depth < 8 {
            for offset in (3..along - 3).step_by(5) {
                let choice = self.random.below(5);
                if choice < 2 {
                    self.grow(exit(bounds, side[choice as usize], offset, 0), depth + 1);
                }
            }
        }
    }

    fn chamber(&mut self, bounds: Bounds) {
        let [wide, high, deep] = bounds.size();
        let mut entrances = Vec::new();
        use Facing::{East, North, South, West};
        for face in [North, South, West, East] {
            let length = if face.sideways() { deep } else { wide };
            let mut offset = 0;
            while offset < length {
                offset += self.random.below(length);
                if offset + 3 > length {
                    break;
                }
                let rise = 1 + self.random.below(high - 4);
                if let Some(mut branch) = self.grow(exit(bounds, face, offset, rise), 0) {
                    let axis = if face.sideways() { 0 } else { 2 };
                    let low = matches!(face, North | West);
                    branch.min[axis] = if low {
                        bounds.min[axis]
                    } else {
                        bounds.max[axis] - 1
                    };
                    branch.max[axis] = branch.min[axis] + 1;
                    entrances.push(branch);
                }
                offset += 4;
            }
        }
        if let PieceKind::Mineshaft(room) = &mut self.pieces[0].kind {
            room.passage = Passage::Chamber(entrances.into_boxed_slice());
        }
    }
}

fn exit(bounds: Bounds, face: Facing, offset: i32, rise: i32) -> Entrance {
    let [x, y, z] = bounds.min;
    let [far_x, _, far_z] = bounds.max;
    let y = y + rise;
    let at = match face {
        Facing::North => [x + offset, y, z - 1],
        Facing::South => [x + offset, y, far_z + 1],
        Facing::West => [x - 1, y, z + offset],
        Facing::East => [far_x + 1, y, z + offset],
    };
    Entrance { at, face }
}

pub(super) fn begin(
    terrain: &impl Terrain,
    random: &mut CarverRandom,
    [x, _, z]: [i32; 3],
    mesa: bool,
) -> Begun {
    random.next_f64();
    let room = Bounds::spanning(
        [x + 2, 50, z + 2],
        [
            x + 9 + random.below(6),
            54 + random.below(6),
            z + 9 + random.below(6),
        ],
    );
    let mut layout = Layout {
        pieces: Vec::new(),
        random,
        mesa,
    };
    layout.push(room, Passage::Chamber(Box::new([])), 0);
    layout.chamber(room);
    let bounds = layout
        .pieces
        .iter()
        .map(|piece| piece.bounds)
        .reduce(Bounds::joined)
        .expect("the chamber starts the mine");
    let rise = if mesa {
        let size = bounds.size();
        let centre = std::array::from_fn::<_, 3, _>(|axis| bounds.min[axis] + size[axis] / 2);
        let sea = terrain.sea_level();
        let surface = terrain.height(Heightmap::WorldSurfaceWg, centre[0], centre[2]);
        let level = if surface <= sea {
            sea
        } else {
            layout.random.between(sea, surface)
        };
        level - centre[1]
    } else {
        let highest = bounds.size()[1] + terrain.generator_min_y() + 1;
        let spare = terrain.sea_level() - 10 - highest;
        highest
            + if spare > 0 {
                layout.random.below(spare)
            } else {
                0
            }
            - bounds.max[1]
    };
    for piece in &mut layout.pieces {
        piece.bounds = piece.bounds.raised(rise);
        if let PieceKind::Mineshaft(piece) = &mut piece.kind
            && let Passage::Chamber(entrances) = &mut piece.passage
        {
            for entrance in entrances {
                *entrance = entrance.raised(rise);
            }
        }
    }
    Begun {
        reference: [x + 8, room.min[1] + rise, z],
        pieces: layout.pieces,
    }
}
