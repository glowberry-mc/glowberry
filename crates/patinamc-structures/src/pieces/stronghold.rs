//! Stronghold layouts and their saved room records. The room sizes,
//! doorways and random choices were fitted to `tools/structure-probe draws`.

use patinamc_features::random::CarverRandom;
use patinamc_nbt::Compound;

use crate::{
    Terrain,
    start::{Bounds, Facing, Piece, PieceKind},
};

use super::Begun;

mod rooms;
pub(super) use rooms::place;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Door {
    Opening,
    Oak,
    Grate,
    Iron,
}

impl Door {
    fn name(self) -> &'static str {
        match self {
            Self::Opening => "OPENING",
            Self::Oak => "WOOD_DOOR",
            Self::Grate => "GRATES",
            Self::Iron => "IRON_DOOR",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Room {
    Entrance,
    Hall { left: bool, right: bool },
    Prison,
    LeftTurn,
    RightTurn,
    Crossroads(u8),
    Stairway,
    Spiral,
    Gallery([bool; 4]),
    LootHall { filled: bool },
    Library { tall: bool },
    Portal { spawned: bool },
    Passage(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HoldPiece {
    room: Room,
    face: Facing,
    depth: u8,
    door: Door,
}

impl HoldPiece {
    pub(crate) fn pending_flag(self, bounds: Bounds) -> Option<(&'static str, (i32, i32))> {
        let (key, spot) = match self.room {
            Room::LootHall { filled: false } => ("Chest", rooms::CORRIDOR_CHEST),
            Room::Portal { spawned: false } => ("Mob", rooms::SILVERFISH_SPAWNER),
            _ => return None,
        };
        let [x, _, z] = super::built::world_position(bounds, self.face, spot);
        Some((key, (x >> 4, z >> 4)))
    }

    pub(crate) fn nbt(self, tag: Compound) -> Compound {
        let id = match self.room {
            Room::Entrance => "minecraft:shstart",
            Room::Hall { .. } => "minecraft:shs",
            Room::Prison => "minecraft:shph",
            Room::LeftTurn => "minecraft:shlt",
            Room::RightTurn => "minecraft:shrt",
            Room::Crossroads(_) => "minecraft:shrc",
            Room::Stairway => "minecraft:shssd",
            Room::Spiral => "minecraft:shsd",
            Room::Gallery(_) => "minecraft:sh5c",
            Room::LootHall { .. } => "minecraft:shcc",
            Room::Library { .. } => "minecraft:shli",
            Room::Portal { .. } => "minecraft:shpr",
            Room::Passage(_) => "minecraft:shfc",
        };
        let tag = tag
            .with("id", id)
            .with("O", self.face as i32)
            .with("GD", i32::from(self.depth))
            .with("EntryDoor", self.door.name());
        match self.room {
            Room::Entrance | Room::Spiral => tag.with("Source", self.room == Room::Entrance),
            Room::Hall { left, right } => tag.with("Left", left).with("Right", right),
            Room::Crossroads(centre) => tag.with("Type", i32::from(centre)),
            Room::Gallery([left_low, left_high, right_low, right_high]) => tag
                .with("leftLow", left_low)
                .with("leftHigh", left_high)
                .with("rightLow", right_low)
                .with("rightHigh", right_high),
            Room::LootHall { filled } => tag.with("Chest", filled),
            Room::Library { tall } => tag.with("Tall", tall),
            Room::Portal { spawned } => tag.with("Mob", spawned),
            Room::Passage(length) => tag.with("Steps", i32::from(length)),
            _ => tag,
        }
    }

    pub(crate) fn read(id: &str, tag: &Compound) -> Option<Self> {
        let small = |key: &str| u8::try_from(tag.int(key)?).ok();
        let room = match id {
            "minecraft:shstart" => Room::Entrance,
            "minecraft:shs" => Room::Hall {
                left: tag.bool("Left")?,
                right: tag.bool("Right")?,
            },
            "minecraft:shph" => Room::Prison,
            "minecraft:shlt" => Room::LeftTurn,
            "minecraft:shrt" => Room::RightTurn,
            "minecraft:shrc" => Room::Crossroads(small("Type")?),
            "minecraft:shssd" => Room::Stairway,
            "minecraft:shsd" => Room::Spiral,
            "minecraft:sh5c" => Room::Gallery([
                tag.bool("leftLow")?,
                tag.bool("leftHigh")?,
                tag.bool("rightLow")?,
                tag.bool("rightHigh")?,
            ]),
            "minecraft:shcc" => Room::LootHall {
                filled: tag.bool("Chest")?,
            },
            "minecraft:shli" => Room::Library {
                tall: tag.bool("Tall")?,
            },
            "minecraft:shpr" => Room::Portal {
                spawned: tag.bool("Mob")?,
            },
            "minecraft:shfc" => Room::Passage(small("Steps")?),
            _ => return None,
        };
        let door = [Door::Opening, Door::Oak, Door::Grate, Door::Iron]
            .into_iter()
            .find(|door| Some(door.name()) == tag.str("EntryDoor"))?;
        Some(Self {
            room,
            door,
            face: Facing::from_saved(tag.int("O")?)?,
            depth: small("GD")?,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlanId {
    Hall,
    Prison,
    LeftTurn,
    RightTurn,
    Crossroads,
    Stairway,
    Spiral,
    Gallery,
    LootHall,
    Library,
    Portal,
}

struct Plan {
    id: PlanId,
    offset: [i32; 3],
    size: [i32; 3],
    weight: i32,
    limit: u8,
    minimum_depth: u8,
}

const fn plan(
    id: PlanId,
    offset: [i32; 3],
    size: [i32; 3],
    weight: i32,
    limit: u8,
    minimum_depth: u8,
) -> Plan {
    Plan {
        id,
        offset,
        size,
        weight,
        limit,
        minimum_depth,
    }
}

const NARROW: [i32; 3] = [-1, -1, 0];
const WIDE: [i32; 3] = [-4, -1, 0];
const DOWN: [i32; 3] = [-1, -7, 0];
const GALLERY: Plan = plan(PlanId::Gallery, [-4, -3, 0], [10, 9, 11], 5, 4, 0);
const PLANS: [Plan; 11] = [
    plan(PlanId::Hall, NARROW, [5, 5, 7], 40, 0, 0),
    plan(PlanId::Prison, NARROW, [9, 5, 11], 5, 5, 0),
    plan(PlanId::LeftTurn, NARROW, [5, 5, 5], 20, 0, 0),
    plan(PlanId::RightTurn, NARROW, [5, 5, 5], 20, 0, 0),
    plan(PlanId::Crossroads, WIDE, [11, 7, 11], 10, 6, 0),
    plan(PlanId::Stairway, DOWN, [5, 11, 8], 5, 5, 0),
    plan(PlanId::Spiral, DOWN, [5, 11, 5], 5, 5, 0),
    GALLERY,
    plan(PlanId::LootHall, NARROW, [5, 5, 7], 5, 4, 0),
    plan(PlanId::Library, WIDE, [14, 11, 15], 10, 2, 5),
    plan(PlanId::Portal, WIDE, [11, 8, 16], 20, 1, 6),
];

#[derive(Clone, Copy)]
struct Section {
    bounds: Bounds,
    piece: HoldPiece,
}

#[derive(Clone, Copy)]
struct Entry {
    at: [i32; 3],
    face: Facing,
    depth: u8,
}

impl Entry {
    fn bounds(self, [dx, dy, dz]: [i32; 3], [wide, high, long]: [i32; 3]) -> Bounds {
        let [x, y, z] = self.at;
        let min = match self.face {
            Facing::South => [x + dx, y + dy, z + dz],
            Facing::North => [x + dx, y + dy, z + dz - long + 1],
            Facing::East => [x + dz, y + dy, z + dx],
            Facing::West => [x + dz - long + 1, y + dy, z + dx],
        };
        let (span_x, span_z) = if self.face.sideways() {
            (long, wide)
        } else {
            (wide, long)
        };
        Bounds {
            min,
            max: [min[0] + span_x - 1, min[1] + high - 1, min[2] + span_z - 1],
        }
    }

    fn section(self, bounds: Bounds, room: Room, door: Door) -> Section {
        Section {
            bounds,
            piece: HoldPiece {
                room,
                door,
                face: self.face,
                depth: self.depth,
            },
        }
    }
}

impl Section {
    fn ahead(self, across: i32, height: i32) -> Entry {
        let [x, y, z] = self.bounds.min;
        let [far_x, _, far_z] = self.bounds.max;
        let y = y + height;
        let at = match self.piece.face {
            Facing::South => [x + across, y, far_z + 1],
            Facing::North => [x + across, y, z - 1],
            Facing::East => [far_x + 1, y, z + across],
            Facing::West => [x - 1, y, z + across],
        };
        Entry {
            at,
            face: self.piece.face,
            depth: self.piece.depth + 1,
        }
    }

    fn side(self, right: bool, height: i32, along: i32) -> Entry {
        let [x, y, z] = self.bounds.min;
        let [far_x, _, far_z] = self.bounds.max;
        let y = y + height;
        let (at, face) = match (self.piece.face.sideways(), right) {
            (false, false) => ([x - 1, y, z + along], Facing::West),
            (false, true) => ([far_x + 1, y, z + along], Facing::East),
            (true, false) => ([x + along, y, z - 1], Facing::North),
            (true, true) => ([x + along, y, far_z + 1], Facing::South),
        };
        Entry {
            at,
            face,
            depth: self.piece.depth + 1,
        }
    }
}

#[derive(Default)]
struct Layout {
    sections: Vec<Section>,
    pending: Vec<usize>,
    used: [u8; PLANS.len()],
    previous: Option<PlanId>,
    portal: bool,
}

impl Layout {
    fn occupied(&self, bounds: Bounds) -> Option<Bounds> {
        self.sections
            .iter()
            .find_map(|section| section.bounds.touches(&bounds).then_some(section.bounds))
    }

    fn add(&mut self, section: Section) {
        self.pending.push(self.sections.len());
        self.sections.push(section);
    }

    fn at_entry(&self, plan: &Plan, entry: Entry, random: &mut CarverRandom) -> Option<Section> {
        let mut bounds = entry.bounds(plan.offset, plan.size);
        if plan.id == PlanId::Library && self.occupied(bounds).is_some() {
            bounds = entry.bounds(plan.offset, [14, 6, 15]);
        }
        if bounds.min[1] <= 10 || self.occupied(bounds).is_some() {
            return None;
        }
        let door = if plan.id == PlanId::Portal {
            Door::Opening
        } else {
            [
                Door::Opening,
                Door::Opening,
                Door::Oak,
                Door::Grate,
                Door::Iron,
            ][random.below(5) as usize]
        };
        let room = match plan.id {
            PlanId::Hall => Room::Hall {
                left: random.below(2) == 0,
                right: random.below(2) == 0,
            },
            PlanId::Prison => Room::Prison,
            PlanId::LeftTurn => Room::LeftTurn,
            PlanId::RightTurn => Room::RightTurn,
            PlanId::Crossroads => Room::Crossroads(random.below(5) as u8),
            PlanId::Stairway => Room::Stairway,
            PlanId::Spiral => Room::Spiral,
            PlanId::Gallery => Room::Gallery([
                random.next_bool(),
                random.next_bool(),
                random.next_bool(),
                random.below(3) > 0,
            ]),
            PlanId::LootHall => Room::LootHall { filled: false },
            PlanId::Library => Room::Library {
                tall: bounds.size()[1] == 11,
            },
            PlanId::Portal => Room::Portal { spawned: false },
        };
        Some(entry.section(bounds, room, door))
    }

    fn connect(&mut self, entry: Entry, random: &mut CarverRandom) {
        let [x, _, z] = self.sections[0].bounds.min;
        if entry.depth > 51 || (entry.at[0] - x).abs() > 112 || (entry.at[2] - z).abs() > 112 {
            return;
        }
        if !self
            .used
            .iter()
            .zip(&PLANS)
            .any(|(&used, plan)| used < plan.limit)
        {
            return;
        }
        let available =
            |index: usize| PLANS[index].limit == 0 || self.used[index] < PLANS[index].limit;
        let weight: i32 = PLANS
            .iter()
            .enumerate()
            .filter(|&(index, _)| available(index))
            .map(|(_, plan)| plan.weight)
            .sum();
        for _ in 0..5 {
            let mut draw = random.below(weight);
            for (index, plan) in PLANS
                .iter()
                .enumerate()
                .filter(|&(index, _)| available(index))
            {
                draw -= plan.weight;
                if draw >= 0 {
                    continue;
                }
                if self.previous == Some(plan.id) || entry.depth < plan.minimum_depth {
                    break;
                }
                if let Some(section) = self.at_entry(plan, entry, random) {
                    self.used[index] += 1;
                    self.previous = Some(plan.id);
                    self.portal |= plan.id == PlanId::Portal;
                    self.add(section);
                    return;
                }
            }
        }
        let Some(neighbour) = self.occupied(entry.bounds(NARROW, [5, 5, 4])) else {
            return;
        };
        if neighbour.min[1] != entry.at[1] - 1 {
            return;
        }
        for length in [3, 2] {
            if !entry.bounds(NARROW, [5, 5, length - 1]).touches(&neighbour) && neighbour.min[1] > 1
            {
                self.add(entry.section(
                    entry.bounds(NARROW, [5, 5, length]),
                    Room::Passage(length as u8),
                    Door::Opening,
                ));
                break;
            }
        }
    }

    fn grow(&mut self, section: Section, random: &mut CarverRandom) {
        match section.piece.room {
            Room::Entrance => {
                let entry = section.ahead(1, 1);
                if let Some(gallery) = self.at_entry(&GALLERY, entry, random) {
                    self.add(gallery);
                } else {
                    self.connect(entry, random);
                }
            }
            Room::Library { .. } | Room::Portal { .. } | Room::Passage(_) => {}
            Room::LeftTurn | Room::RightTurn => {
                let reverse = matches!(section.piece.face, Facing::South | Facing::West);
                let right = (section.piece.room == Room::RightTurn) ^ reverse;
                self.connect(section.side(right, 1, 1), random);
            }
            Room::Crossroads(_) => {
                self.connect(section.ahead(4, 1), random);
                self.connect(section.side(false, 1, 4), random);
                self.connect(section.side(true, 1, 4), random);
            }
            Room::Gallery(exits) => {
                self.connect(section.ahead(5, 1), random);
                let reverse = matches!(section.piece.face, Facing::North | Facing::West);
                let [low, high] = if reverse { [5, 3] } else { [3, 5] };
                for ((right, height, along), open) in [
                    (false, low, 1),
                    (false, high, 7),
                    (true, low, 1),
                    (true, high, 7),
                ]
                .into_iter()
                .zip(exits)
                {
                    if open {
                        self.connect(section.side(right, height, along), random);
                    }
                }
            }
            Room::Hall { left, right } => {
                self.connect(section.ahead(1, 1), random);
                if left {
                    self.connect(section.side(false, 1, 2), random);
                }
                if right {
                    self.connect(section.side(true, 1, 2), random);
                }
            }
            _ => self.connect(section.ahead(1, 1), random),
        }
    }
}

pub(super) fn begin(
    terrain: &impl Terrain,
    [x, _, z]: [i32; 3],
    seed: i64,
    allows: impl FnOnce([i32; 3]) -> bool,
) -> Option<Begun> {
    let reference = [x, 0, z];
    if !allows(reference) {
        return None;
    }
    let mut random = CarverRandom::default();
    let mut layout = Layout::default();
    let mut attempt = seed;
    loop {
        random.chunk_seed(attempt, x >> 4, z >> 4);
        attempt = attempt.wrapping_add(1);
        let entrance = Section {
            bounds: Bounds::spanning([x + 2, 64, z + 2], [x + 6, 74, z + 6]),
            piece: HoldPiece {
                room: Room::Entrance,
                face: Facing::DRAWN[random.below(4) as usize],
                depth: 0,
                door: Door::Opening,
            },
        };
        layout.sections.clear();
        layout.used.fill(0);
        layout.previous = None;
        layout.sections.push(entrance);
        layout.grow(entrance, &mut random);
        while !layout.pending.is_empty() {
            let index = layout
                .pending
                .remove(random.below(layout.pending.len() as i32) as usize);
            layout.grow(layout.sections[index], &mut random);
        }
        if layout.portal {
            break;
        }
    }
    let bounds = layout
        .sections
        .iter()
        .map(|section| section.bounds)
        .reduce(Bounds::joined)?;
    let baseline = bounds.size()[1] + terrain.min_y() + 1;
    let ceiling = terrain.sea_level() - 10;
    let highest = if baseline < ceiling {
        baseline + random.below(ceiling - baseline)
    } else {
        baseline
    };
    let rise = highest - bounds.max[1];
    Some(Begun {
        reference,
        pieces: layout
            .sections
            .into_iter()
            .map(|section| Piece {
                bounds: section.bounds.raised(rise),
                kind: PieceKind::Stronghold(section.piece),
            })
            .collect(),
    })
}
