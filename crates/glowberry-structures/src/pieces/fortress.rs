//! Nether fortress layouts and their saved pieces. The weights, limits,
//! exits and random choices were fitted to `tools/structure-probe draws`
//! over 340 seeds, each of which replays draw for draw.
//!
//! A fortress is two kinds of building. Bridges branch from the crossing
//! it starts with, and the one gatehouse leads into roofed corridors.
//! Each way out of a piece draws what follows from its kind's list.

use glowberry_features::random::CarverRandom;
use glowberry_nbt::Compound;

use crate::start::{Bounds, Facing, Piece, PieceKind};

use super::{Begun, built::Entry};

mod parts;
pub(super) use parts::place;

/// What a piece is, with what it has to remember between chunks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    /// Two bridges crossing, which every fortress starts with.
    Crossing,
    Bridge,
    /// A bridge that breaks off, its ragged end drawn from this seed.
    BrokenBridge(i32),
    /// A small roofless room with ways out on three sides.
    Junction,
    Stairwell,
    /// The platform a blaze spawner stands on, once it has been placed.
    BlazePlatform {
        spawner: bool,
    },
    /// The hall round a lava well where bridges give way to corridors.
    Gatehouse,
    Corridor,
    Crossroads,
    /// A corridor's turn, and whether it still owes a chest.
    Turn {
        right: bool,
        chest: bool,
    },
    Steps,
    Balcony,
    WartRoom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FortPiece {
    part: Part,
    face: Facing,
    depth: u8,
}

impl FortPiece {
    /// The flag a piece still has to change, the value it takes and the
    /// chunk that changes it.
    pub(crate) fn pending_flag(self, bounds: Bounds) -> Option<(&'static str, bool, (i32, i32))> {
        let (key, value, spot) = match self.part {
            Part::BlazePlatform { spawner: false } => ("Mob", true, parts::SPAWNER),
            Part::Turn { right, chest: true } => ("Chest", false, parts::turn_chest(right)),
            _ => return None,
        };
        let [x, _, z] = super::built::world_position(bounds, self.face, spot);
        Some((key, value, (x >> 4, z >> 4)))
    }

    pub(crate) fn nbt(self, tag: Compound) -> Compound {
        let id = match self.part {
            Part::Crossing => "minecraft:nebcr",
            Part::Bridge => "minecraft:nebs",
            Part::BrokenBridge(_) => "minecraft:nebef",
            Part::Junction => "minecraft:nerc",
            Part::Stairwell => "minecraft:nesr",
            Part::BlazePlatform { .. } => "minecraft:nemt",
            Part::Gatehouse => "minecraft:nece",
            Part::Corridor => "minecraft:nesc",
            Part::Crossroads => "minecraft:nescsc",
            Part::Turn { right: true, .. } => "minecraft:nescrt",
            Part::Turn { right: false, .. } => "minecraft:nesclt",
            Part::Steps => "minecraft:neccs",
            Part::Balcony => "minecraft:nectb",
            Part::WartRoom => "minecraft:necsr",
        };
        let tag = tag
            .with("id", id)
            .with("O", self.face as i32)
            .with("GD", i32::from(self.depth));
        match self.part {
            Part::BrokenBridge(seed) => tag.with("Seed", seed),
            Part::BlazePlatform { spawner } => tag.with("Mob", spawner),
            Part::Turn { chest, .. } => tag.with("Chest", chest),
            _ => tag,
        }
    }

    pub(crate) fn read(id: &str, tag: &Compound) -> Option<Self> {
        let turn = |right| {
            Some(Part::Turn {
                right,
                chest: tag.bool("Chest")?,
            })
        };
        let part = match id {
            "minecraft:nebcr" => Part::Crossing,
            "minecraft:nebs" => Part::Bridge,
            "minecraft:nebef" => Part::BrokenBridge(tag.int("Seed")?),
            "minecraft:nerc" => Part::Junction,
            "minecraft:nesr" => Part::Stairwell,
            "minecraft:nemt" => Part::BlazePlatform {
                spawner: tag.bool("Mob")?,
            },
            "minecraft:nece" => Part::Gatehouse,
            "minecraft:nesc" => Part::Corridor,
            "minecraft:nescsc" => Part::Crossroads,
            "minecraft:nescrt" => turn(true)?,
            "minecraft:nesclt" => turn(false)?,
            "minecraft:neccs" => Part::Steps,
            "minecraft:nectb" => Part::Balcony,
            "minecraft:necsr" => Part::WartRoom,
            _ => return None,
        };
        Some(Self {
            part,
            face: Facing::from_saved(tag.int("O")?)?,
            depth: u8::try_from(tag.int("GD")?).ok()?,
        })
    }
}

/// One choice for what follows a way out.
struct Plan {
    /// The part as it starts out, before a turn draws its chest.
    part: Part,
    /// Where its box starts from the entry, facing south.
    offset: [i32; 3],
    size: [i32; 3],
    weight: i32,
    /// How many a fortress may hold, or 0 for any number.
    limit: u8,
    /// Whether one may follow another directly.
    repeats: bool,
}

const fn plan(
    part: Part,
    offset: [i32; 3],
    size: [i32; 3],
    weight: i32,
    limit: u8,
    repeats: bool,
) -> Plan {
    Plan {
        part,
        offset,
        size,
        weight,
        limit,
        repeats,
    }
}

/// A bridge stands three blocks above its box's floor, on its piers.
const RAISED: [i32; 3] = [-1, -3, 0];
const LEVEL: [i32; 3] = [-1, 0, 0];
const ROOM: [i32; 3] = [-2, 0, 0];
const HALL: [i32; 3] = [-5, -3, 0];
const PASSAGE: [i32; 3] = [5, 7, 5];
const BROKEN_BRIDGE: [i32; 3] = [5, 10, 8];

const BRIDGES: [Plan; 6] = [
    plan(Part::Bridge, RAISED, [5, 10, 19], 30, 0, true),
    plan(Part::Crossing, [-8, -3, 0], [19, 10, 19], 10, 4, false),
    plan(Part::Junction, ROOM, [7, 9, 7], 10, 4, false),
    plan(Part::Stairwell, ROOM, [7, 11, 7], 10, 3, false),
    plan(
        Part::BlazePlatform { spawner: false },
        ROOM,
        [7, 8, 9],
        5,
        2,
        false,
    ),
    plan(Part::Gatehouse, HALL, [13, 14, 13], 5, 1, false),
];

const TURN: Part = Part::Turn {
    right: true,
    chest: false,
};
const CORRIDORS: [Plan; 7] = [
    plan(Part::Corridor, LEVEL, PASSAGE, 25, 0, true),
    plan(Part::Crossroads, LEVEL, PASSAGE, 15, 5, false),
    plan(TURN, LEVEL, PASSAGE, 5, 10, false),
    plan(
        Part::Turn {
            right: false,
            chest: false,
        },
        LEVEL,
        PASSAGE,
        5,
        10,
        false,
    ),
    plan(Part::Steps, [-1, -7, 0], [5, 14, 10], 10, 3, true),
    plan(Part::Balcony, [-3, 0, 0], [9, 7, 9], 7, 2, false),
    plan(Part::WartRoom, HALL, [13, 14, 13], 5, 2, false),
];

/// How far a piece may lie from the first before only a broken bridge
/// follows it, in pieces and in blocks.
const DEEPEST: u8 = 30;
const REACH: i32 = 112;

/// The heights a fortress is moved between once it is laid out.
const LOWEST: i32 = 48;
const HIGHEST: i32 = 70;

#[derive(Clone, Copy)]
struct Section {
    bounds: Bounds,
    piece: FortPiece,
}

impl Section {
    fn ahead(self, across: i32, height: i32) -> Entry {
        let FortPiece { face, depth, .. } = self.piece;
        Entry::ahead(self.bounds, face, depth, across, height)
    }

    fn side(self, right: bool, height: i32, along: i32) -> Entry {
        let FortPiece { face, depth, .. } = self.piece;
        Entry::beside(self.bounds, face, depth, right, height, along)
    }
}

#[derive(Default)]
struct Layout {
    sections: Vec<Section>,
    pending: Vec<usize>,
    /// How many of each plan stand, bridges then corridors.
    used: [[u8; CORRIDORS.len()]; 2],
    /// The part the last drawn plan started as.
    previous: Option<Part>,
}

impl Layout {
    fn occupied(&self, bounds: Bounds) -> bool {
        self.sections
            .iter()
            .any(|section| section.bounds.touches(&bounds))
    }

    fn add(&mut self, entry: Entry, bounds: Bounds, part: Part) {
        self.pending.push(self.sections.len());
        self.sections.push(Section {
            bounds,
            piece: FortPiece {
                part,
                face: entry.face,
                depth: entry.depth,
            },
        });
    }

    /// Draws what stands at a way out. Five draws from the plans still
    /// allowed may each fall on one that doesn't fit, and then a broken
    /// bridge closes the way if it has room itself.
    fn connect(&mut self, entry: Entry, corridors: bool, random: &mut CarverRandom) {
        let [x, _, z] = self.sections[0].bounds.min;
        let near = (entry.at[0] - x).abs() <= REACH && (entry.at[2] - z).abs() <= REACH;
        if near && entry.depth <= DEEPEST && self.draw(entry, corridors, random) {
            return;
        }
        let bounds = entry.bounds(RAISED, BROKEN_BRIDGE);
        if !self.occupied(bounds) {
            // Out of reach its seed is still drawn, and the bridge dropped.
            let seed = random.next_i32();
            if near {
                self.add(entry, bounds, Part::BrokenBridge(seed));
            }
        }
    }

    fn draw(&mut self, entry: Entry, corridors: bool, random: &mut CarverRandom) -> bool {
        let plans: &[Plan] = if corridors { &CORRIDORS } else { &BRIDGES };
        let used = self.used[usize::from(corridors)];
        let allowed = |index: usize| plans[index].limit == 0 || used[index] < plans[index].limit;
        // Once every limited plan is used up, nothing more is drawn.
        if !(0..plans.len()).any(|index| plans[index].limit > 0 && allowed(index)) {
            return false;
        }
        let weight: i32 = (0..plans.len())
            .filter(|&index| allowed(index))
            .map(|index| plans[index].weight)
            .sum();
        for _ in 0..5 {
            let mut draw = random.below(weight);
            for (index, plan) in plans
                .iter()
                .enumerate()
                .filter(|&(index, _)| allowed(index))
            {
                draw -= plan.weight;
                if draw >= 0 {
                    continue;
                }
                if self.previous == Some(plan.part) && !plan.repeats {
                    break;
                }
                // A plan with no room passes the draw on to the next.
                let bounds = entry.bounds(plan.offset, plan.size);
                if self.occupied(bounds) {
                    continue;
                }
                let part = match plan.part {
                    Part::Turn { right, .. } => Part::Turn {
                        right,
                        chest: random.below(3) == 0,
                    },
                    part => part,
                };
                self.used[usize::from(corridors)][index] += 1;
                self.previous = Some(plan.part);
                self.add(entry, bounds, part);
                return true;
            }
        }
        false
    }

    fn grow(&mut self, section: Section, random: &mut CarverRandom) {
        match section.piece.part {
            Part::Crossing => {
                self.connect(section.ahead(8, 3), false, random);
                self.connect(section.side(false, 3, 8), false, random);
                self.connect(section.side(true, 3, 8), false, random);
            }
            Part::Bridge => self.connect(section.ahead(1, 3), false, random),
            Part::Junction => {
                self.connect(section.ahead(2, 0), false, random);
                self.connect(section.side(false, 0, 2), false, random);
                self.connect(section.side(true, 0, 2), false, random);
            }
            Part::Stairwell => self.connect(section.side(true, 6, 2), false, random),
            Part::Gatehouse => self.connect(section.ahead(5, 3), true, random),
            Part::Crossroads => {
                self.connect(section.ahead(1, 0), true, random);
                self.connect(section.side(false, 0, 1), true, random);
                self.connect(section.side(true, 0, 1), true, random);
            }
            Part::Turn { right, .. } => self.connect(section.side(right, 0, 1), true, random),
            Part::Corridor | Part::Steps => self.connect(section.ahead(1, 0), true, random),
            Part::Balcony => {
                // Its ways out are at the end it is entered from, and
                // one in eight leads back out onto a bridge.
                let along = if matches!(section.piece.face, Facing::West | Facing::North) {
                    5
                } else {
                    1
                };
                for right in [false, true] {
                    let corridors = random.below(8) > 0;
                    self.connect(section.side(right, 0, along), corridors, random);
                }
            }
            Part::WartRoom => {
                self.connect(section.ahead(5, 3), true, random);
                self.connect(section.ahead(5, 11), true, random);
            }
            Part::BrokenBridge(_) | Part::BlazePlatform { .. } => {}
        }
    }
}

pub(super) fn begin(random: &mut CarverRandom, [x, _, z]: [i32; 3]) -> Begun {
    let mut layout = Layout::default();
    let crossing = Section {
        bounds: Bounds::spanning([x + 2, 64, z + 2], [x + 20, 73, z + 20]),
        piece: FortPiece {
            part: Part::Crossing,
            face: Facing::DRAWN[random.below(4) as usize],
            depth: 0,
        },
    };
    layout.sections.push(crossing);
    layout.grow(crossing, random);
    while !layout.pending.is_empty() {
        let index = layout
            .pending
            .remove(random.below(layout.pending.len() as i32) as usize);
        layout.grow(layout.sections[index], random);
    }
    let bounds = layout
        .sections
        .iter()
        .map(|section| section.bounds)
        .reduce(Bounds::joined)
        .expect("a fortress has its crossing");
    // The whole fortress moves to a drawn height where it has room to.
    let spare = HIGHEST - LOWEST + 1 - bounds.size()[1];
    let bottom = if spare > 1 {
        LOWEST + random.below(spare)
    } else {
        LOWEST
    };
    let rise = bottom - bounds.min[1];
    Begun {
        reference: [x, 64, z],
        pieces: layout
            .sections
            .into_iter()
            .map(|section| Piece {
                bounds: section.bounds.raised(rise),
                kind: PieceKind::Fortress(section.piece),
            })
            .collect(),
    }
}
