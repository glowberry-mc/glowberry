//! Turning and mirroring: where a block of a template lands, and what its
//! state becomes.
//!
//! The position rule was fitted to the boxes in `tools/structure-probe
//! starts` dumps. The state rules were written property by property and
//! checked against `tools/structure-probe rotations`, which lists every
//! block state turned and mirrored by vanilla.

use glowberry_data::BlockState;

/// Turns about the vertical axis, clockwise seen from above, in the order
/// vanilla picks among them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rotation {
    #[default]
    None,
    Quarter,
    Half,
    ThreeQuarters,
}

/// Flips, named as vanilla's saves name them: `LeftRight` flips z and
/// `FrontBack` flips x.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mirror {
    #[default]
    None,
    LeftRight,
    FrontBack,
}

const COMPASS: [&str; 4] = ["north", "east", "south", "west"];

/// The compass point `turns` quarter turns clockwise of `direction`, or
/// `None` for anything that isn't one.
fn turn_compass(direction: &str, turns: usize) -> Option<&'static str> {
    let index = COMPASS.iter().position(|d| *d == direction)?;
    Some(COMPASS[(index + turns) % 4])
}

/// A compass point flipped across the axis a mirror flips.
fn flip_compass(direction: &'static str, mirror: Mirror) -> &'static str {
    match (mirror, direction) {
        (Mirror::LeftRight, "north") => "south",
        (Mirror::LeftRight, "south") => "north",
        (Mirror::FrontBack, "east") => "west",
        (Mirror::FrontBack, "west") => "east",
        _ => direction,
    }
}

/// Where something on a wall faces once its template is laid, both counted
/// clockwise from south. These are turned before they are flipped, the other
/// way round from blocks.
pub fn hanging(facing: u8, mirror: Mirror, rotation: Rotation) -> u8 {
    let turned = (facing % 4 + rotation as u8) % 4;
    match mirror {
        Mirror::None => turned,
        Mirror::LeftRight => (6 - turned) % 4,
        Mirror::FrontBack => (4 - turned) % 4,
    }
}

impl Rotation {
    pub const ALL: [Self; 4] = [Self::None, Self::Quarter, Self::Half, Self::ThreeQuarters];

    /// The name vanilla saves it under.
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "NONE",
            Self::Quarter => "CLOCKWISE_90",
            Self::Half => "CLOCKWISE_180",
            Self::ThreeQuarters => "COUNTERCLOCKWISE_90",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|rotation| rotation.name() == name)
    }

    fn turns(self) -> usize {
        self as usize
    }

    /// Whether x and z change places.
    pub fn swaps_axes(self) -> bool {
        matches!(self, Self::Quarter | Self::ThreeQuarters)
    }

    /// Where `x`, `z` lands when turned about `pivot`.
    pub fn turn(self, [x, z]: [i32; 2], [pivot_x, pivot_z]: [i32; 2]) -> [i32; 2] {
        match self {
            Self::None => [x, z],
            Self::Quarter => [pivot_x + pivot_z - z, pivot_z - pivot_x + x],
            Self::Half => [2 * pivot_x - x, 2 * pivot_z - z],
            Self::ThreeQuarters => [pivot_x - pivot_z + z, pivot_x + pivot_z - x],
        }
    }

    /// A state turned with its template.
    pub fn state(self, state: BlockState) -> BlockState {
        let turns = self.turns();
        if turns == 0 || keeps_sides(state) {
            return state;
        }
        let mut turned = state;
        let mut sides: [Option<&'static str>; 4] = [None; 4];
        for (name, value) in state.properties() {
            let new = match name {
                "facing" | "horizontal_facing" => turn_compass(value, turns),
                "axis" if self.swaps_axes() => match value {
                    "x" => Some("z"),
                    "z" => Some("x"),
                    _ => None,
                },
                "rotation" => value
                    .parse::<usize>()
                    .ok()
                    .and_then(|sixteenth| SIXTEENTHS.get((sixteenth + 4 * turns) % 16).copied()),
                "shape" => turn_rail(value, turns),
                "orientation" => turn_orientation(value, turns),
                "north" | "east" | "south" | "west" => {
                    let index = COMPASS.iter().position(|d| *d == name).expect("a side");
                    sides[(index + turns) % 4] = Some(value);
                    None
                }
                _ => None,
            };
            if let Some(new) = new {
                turned = turned.with_str(name, new).unwrap_or(turned);
            }
        }
        // A block with a side on each compass point hands each to the next.
        if sides.iter().all(Option::is_some) {
            for (name, value) in COMPASS.iter().zip(sides) {
                let value = value.expect("checked above");
                turned = turned.with_str(name, value).unwrap_or(turned);
            }
        }
        turned
    }
}

/// Fire and chorus plants have a side on each compass point that vanilla
/// neither turns nor flips.
fn keeps_sides(state: BlockState) -> bool {
    matches!(
        state.block().name(),
        "minecraft:fire" | "minecraft:chorus_plant"
    )
}

/// The values of a sixteenth-turn `rotation` property.
const SIXTEENTHS: [&str; 16] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15",
];

/// A rail's shape turned. Stairs keep theirs: it is relative to their facing.
fn turn_rail(shape: &str, turns: usize) -> Option<&'static str> {
    const STRAIGHT: [&str; 2] = ["north_south", "east_west"];
    const SLOPES: [&str; 4] = [
        "ascending_north",
        "ascending_east",
        "ascending_south",
        "ascending_west",
    ];
    const CORNERS: [&str; 4] = ["north_east", "south_east", "south_west", "north_west"];
    if let Some(index) = STRAIGHT.iter().position(|s| *s == shape) {
        return Some(STRAIGHT[(index + turns) % 2]);
    }
    [SLOPES, CORNERS].iter().find_map(|cycle| {
        let index = cycle.iter().position(|s| *s == shape)?;
        Some(cycle[(index + turns) % 4])
    })
}

/// A jigsaw or crafter orientation turned: `front_top`, of which one is
/// up or down and the other a compass point.
fn turn_orientation(orientation: &str, turns: usize) -> Option<&'static str> {
    const ALL: [&str; 12] = [
        "down_east",
        "down_north",
        "down_south",
        "down_west",
        "up_east",
        "up_north",
        "up_south",
        "up_west",
        "west_up",
        "east_up",
        "north_up",
        "south_up",
    ];
    let (front, top) = orientation.split_once('_')?;
    let turned =
        |part: &str| turn_compass(part, turns).unwrap_or(if part == "up" { "up" } else { "down" });
    let (front, top) = (turned(front), turned(top));
    ALL.into_iter().find(|name| {
        name.split_once('_')
            .is_some_and(|(a, b)| a == front && b == top)
    })
}

impl Mirror {
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "NONE",
            Self::LeftRight => "LEFT_RIGHT",
            Self::FrontBack => "FRONT_BACK",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [Self::None, Self::LeftRight, Self::FrontBack]
            .into_iter()
            .find(|mirror| mirror.name() == name)
    }

    /// Where `x`, `z` lands when flipped: across the template's own first
    /// row or column, before any turn.
    pub fn flip(self, [x, z]: [i32; 2]) -> [i32; 2] {
        match self {
            Self::None => [x, z],
            Self::LeftRight => [x, -z],
            Self::FrontBack => [-x, z],
        }
    }

    /// A state flipped with its template.
    pub fn state(self, state: BlockState) -> BlockState {
        // Vanilla leaves an anvil facing the way it did.
        if self == Self::None || keeps_sides(state) || state.block().name().ends_with("anvil") {
            return state;
        }
        let mut flipped = state;
        let mut set = |name: &str, value: &str| {
            flipped = flipped.with_str(name, value).unwrap_or(flipped);
        };
        let facing = state.get_str("facing");
        // Whether the flip turns the way the block faces right round.
        let reverses = facing.is_some_and(|facing| flip_compass(facing, self) != facing);
        for (name, value) in state.properties() {
            match name {
                "facing" | "horizontal_facing" => set(name, flip_compass(value, self)),
                "rotation" => {
                    if let Ok(sixteenth) = value.parse::<usize>() {
                        let flipped = match self {
                            Self::LeftRight => (24 - sixteenth) % 16,
                            _ => (16 - sixteenth) % 16,
                        };
                        set(name, SIXTEENTHS[flipped]);
                    }
                }
                "north" | "east" | "south" | "west" => {
                    let from = flip_compass(
                        COMPASS[COMPASS.iter().position(|d| *d == name).expect("a side")],
                        self,
                    );
                    if let Some(value) = state.get_str(from) {
                        set(name, value);
                    }
                }
                "shape" => {
                    if let Some(shape) = flip_shape(value, self, reverses) {
                        set(name, shape);
                    }
                }
                // A door's hinge changes sides whichever way it faces. A
                // double chest's halves keep their `type`.
                "hinge" => set(name, if value == "left" { "right" } else { "left" }),
                "orientation" => {
                    if let Some((front, top)) = value.split_once('_') {
                        let flip = |part: &str| match part {
                            "north" | "east" | "south" | "west" => flip_compass(
                                COMPASS[COMPASS.iter().position(|d| *d == part).expect("a side")],
                                self,
                            )
                            .to_owned(),
                            other => other.to_owned(),
                        };
                        set(name, &format!("{}_{}", flip(front), flip(top)));
                    }
                }
                _ => {}
            }
        }
        flipped
    }
}

/// A rail's or a stair's shape flipped. A stair's is relative to its
/// facing, and vanilla changes it only when the flip turned the facing
/// round: `LeftRight` then swaps left and right, `FrontBack` only for outer
/// corners.
fn flip_shape(shape: &str, mirror: Mirror, reverses: bool) -> Option<&'static str> {
    let stair = match shape {
        "inner_left" => Some((false, "inner_right")),
        "inner_right" => Some((false, "inner_left")),
        "outer_left" => Some((true, "outer_right")),
        "outer_right" => Some((true, "outer_left")),
        _ => None,
    };
    if let Some((outer, other)) = stair {
        return (reverses && (outer || mirror == Mirror::LeftRight)).then_some(other);
    }
    let parts: Vec<&'static str> = shape
        .split('_')
        .map(|part| match part {
            "ascending" => "ascending",
            "north" => flip_compass("north", mirror),
            "east" => flip_compass("east", mirror),
            "south" => flip_compass("south", mirror),
            "west" => flip_compass("west", mirror),
            _ => "",
        })
        .collect();
    const RAILS: [&str; 10] = [
        "north_south",
        "east_west",
        "ascending_east",
        "ascending_west",
        "ascending_north",
        "ascending_south",
        "south_east",
        "south_west",
        "north_west",
        "north_east",
    ];
    let [a, b] = parts[..] else { return None };
    RAILS.into_iter().find(|rail| {
        rail.split_once('_')
            .is_some_and(|(x, y)| (x == a && y == b) || (x == b && y == a && a != "ascending"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pivot rule against boxes vanilla saved for igloo pieces: the top,
    /// 7 by 8, turned about 3, 5.
    #[test]
    fn hanging_things_turn_before_they_flip() {
        // From `structure_blocks.py creatures`: south, west, north and east.
        for (mirror, rotation, faces) in [
            (Mirror::None, Rotation::Quarter, [1, 2, 3, 0]),
            (Mirror::None, Rotation::ThreeQuarters, [3, 0, 1, 2]),
            (Mirror::LeftRight, Rotation::None, [2, 1, 0, 3]),
            (Mirror::LeftRight, Rotation::Quarter, [1, 0, 3, 2]),
            (Mirror::FrontBack, Rotation::None, [0, 3, 2, 1]),
            (Mirror::FrontBack, Rotation::Quarter, [3, 2, 1, 0]),
            (Mirror::FrontBack, Rotation::Half, [2, 1, 0, 3]),
        ] {
            let turned = [0, 1, 2, 3].map(|facing| hanging(facing, mirror, rotation));
            assert_eq!(turned, faces, "{mirror:?} {rotation:?}");
        }
    }

    #[test]
    fn positions_turn_about_a_pivot() {
        let corners = |rotation: Rotation| {
            let [a, b] = [[0, 0], [6, 7]].map(|corner| rotation.turn(corner, [3, 5]));
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[0].max(b[0]),
                a[1].max(b[1]),
            ]
        };
        assert_eq!(corners(Rotation::None), [0, 0, 6, 7]);
        assert_eq!(corners(Rotation::Quarter), [1, 2, 8, 8]);
        assert_eq!(corners(Rotation::Half), [0, 3, 6, 10]);
        assert_eq!(corners(Rotation::ThreeQuarters), [-2, 2, 5, 8]);
    }

    /// Every block state turned and mirrored, against the probe's
    /// `rotations` dump.
    #[test]
    fn states_match_vanilla() {
        let Some(dir) = std::env::var_os("GLOWBERRY_STRUCTURE_PROBE") else {
            eprintln!("GLOWBERRY_STRUCTURE_PROBE unset: block state rotations not checked");
            return;
        };
        let text = std::fs::read_to_string(std::path::Path::new(&dir).join("rotations.txt"))
            .unwrap_or_else(|err| {
                eprintln!("GLOWBERRY_INCOMPLETE_RECORDING");
                panic!("missing rotations.txt: {err}");
            });
        // Failures grouped by which properties differ, with the blocks
        // sharing each and one example, so a failure stays readable.
        let mut wrong: std::collections::BTreeMap<String, (Vec<&str>, String, usize)> =
            Default::default();
        let mut checked = 0;
        for line in text.lines() {
            let Some(ids) = line.strip_prefix("rotation ") else {
                continue;
            };
            let ids: Vec<u16> = ids.split(' ').map(|id| id.parse().unwrap()).collect();
            let state = BlockState(ids[0]);
            let ours = [
                Rotation::Quarter.state(state),
                Rotation::Half.state(state),
                Rotation::ThreeQuarters.state(state),
                Mirror::LeftRight.state(state),
                Mirror::FrontBack.state(state),
            ];
            for (index, (ours, theirs)) in ours.iter().zip(&ids[1..]).enumerate() {
                if ours.0 == *theirs {
                    continue;
                }
                let theirs = BlockState(*theirs);
                let differing: Vec<&str> = ours
                    .properties()
                    .zip(theirs.properties())
                    .filter(|(ours, theirs)| ours != theirs)
                    .map(|((name, _), _)| name)
                    .collect();
                let entry = wrong
                    .entry(format!("change {index} on {}", differing.join(",")))
                    .or_insert_with(|| {
                        let example = format!(
                            "{:?}: ours {:?}, theirs {:?}",
                            state.properties().collect::<Vec<_>>(),
                            ours.properties().collect::<Vec<_>>(),
                            theirs.properties().collect::<Vec<_>>(),
                        );
                        (Vec::new(), example, 0)
                    });
                let name = state.block().name();
                if entry.0.last() != Some(&name) {
                    entry.0.push(name);
                }
                entry.2 += 1;
            }
            checked += 1;
        }
        if checked <= 30_000 {
            eprintln!("GLOWBERRY_INCOMPLETE_RECORDING");
            panic!("the dump is short: {checked} states");
        }
        let report: Vec<String> = wrong
            .iter()
            .map(|(what, (blocks, example, count))| {
                format!("{what}: {count} states of {blocks:?}\n  {example}")
            })
            .collect();
        assert!(wrong.is_empty(), "{}", report.join("\n"));
    }
}
