//! Caves and canyons: random walks of ellipsoids that hollow out terrain.
//!
//! A carver starts in some chunks and wanders up to seven chunks away, so
//! carving one chunk replays every walk that starts nearby and keeps only
//! the cells inside it. What a walk draws, in what order, and which cells it
//! hands out, were read off `tools/feature-probe` traces of vanilla's
//! carvers and checked cell for cell against its `carvers` dumps.

use std::f32::consts::PI;

use serde_json::Value;

use crate::{
    random::CarverRandom,
    trig::{cos, sin},
    value::{Bounds, FloatProvider, HeightProvider, IntProvider},
};

/// How many steps a walk takes at most: seven chunks' worth.
const WALK: i32 = 112;

/// A chunk's position in chunks.
pub type ChunkXZ = (i32, i32);

/// What a carver needs to know about the chunk it carves.
pub struct Target<'a, F> {
    pub chunk: ChunkXZ,
    pub bounds: Bounds,
    /// The highest layer a carver may reach.
    pub top: i32,
    /// Receives chunk-local x, world y and chunk-local z of each carved cell.
    pub carve: &'a mut F,
}

#[derive(Clone, Debug)]
pub enum Carver {
    Cave(Cave),
    Canyon(Canyon),
}

#[derive(Clone, Debug)]
pub struct Cave {
    probability: f32,
    y: HeightProvider,
    count: IntProvider,
    thickness: FloatProvider,
    /// Whether one tunnel in ten is made thicker at random.
    weird_thickness: bool,
    room_vertical: FloatProvider,
    horizontal: FloatProvider,
    vertical: FloatProvider,
    start_vertical: FloatProvider,
    floor: FloatProvider,
}

#[derive(Clone, Debug)]
pub struct Canyon {
    probability: f32,
    y: HeightProvider,
    vertical_rotation: FloatProvider,
    distance: FloatProvider,
    thickness: FloatProvider,
    width_smoothness: i32,
    horizontal_factor: FloatProvider,
    vertical_default: f32,
    vertical_centre: f32,
    y_scale: FloatProvider,
}

fn provider(json: &Value, key: &str) -> FloatProvider {
    FloatProvider::parse(&json[key])
}

impl Carver {
    pub fn parse(json: &Value) -> Self {
        let probability = json["probability"].as_f64().expect("no probability") as f32;
        let y = HeightProvider::parse(&json["y"]);
        match json["type"].as_str() {
            Some("minecraft:cave") => Self::Cave(Cave {
                probability,
                y,
                count: IntProvider::parse(&json["count"]),
                thickness: provider(json, "thickness"),
                weird_thickness: json["weird_thickness_bias"].as_bool().unwrap_or(false),
                room_vertical: provider(json, "room_vertical_radius_multiplier"),
                horizontal: provider(json, "horizontal_radius_multiplier"),
                vertical: provider(json, "vertical_radius_multiplier"),
                start_vertical: json
                    .get("start_vertical_radius_multiplier")
                    .map_or(FloatProvider::Constant(1.0), FloatProvider::parse),
                floor: provider(json, "floor_level"),
            }),
            Some("minecraft:canyon") => {
                let shape = &json["shape"];
                let number = |key: &str| shape[key].as_f64().expect("canyon shape number") as f32;
                Self::Canyon(Canyon {
                    probability,
                    y,
                    vertical_rotation: provider(json, "vertical_rotation"),
                    distance: provider(shape, "distance_factor"),
                    thickness: provider(shape, "thickness"),
                    width_smoothness: shape["width_smoothness"].as_i64().expect("smoothness")
                        as i32,
                    horizontal_factor: provider(shape, "horizontal_radius_factor"),
                    vertical_default: number("vertical_radius_default_factor"),
                    vertical_centre: number("vertical_radius_center_factor"),
                    y_scale: provider(shape, "y_scale"),
                })
            }
            other => panic!("unknown carver type {other:?}"),
        }
    }

    /// Whether the carver starts in a chunk whose random this is.
    pub fn starts(&self, random: &mut CarverRandom) -> bool {
        let probability = match self {
            Self::Cave(cave) => cave.probability,
            Self::Canyon(canyon) => canyon.probability,
        };
        random.next_f32() <= probability
    }

    /// Replays the walks that start in chunk `origin`, handing `target`
    /// the cells that fall inside it. `random` must have just decided that
    /// the carver starts there.
    pub fn carve<F: FnMut(i32, i32, i32)>(
        &self,
        random: &mut CarverRandom,
        origin: ChunkXZ,
        target: &mut Target<'_, F>,
    ) {
        match self {
            Self::Cave(cave) => cave.carve(random, origin, target),
            Self::Canyon(canyon) => canyon.carve(random, origin, target),
        }
    }
}

/// Where a walk is and where it is heading.
#[derive(Clone, Copy)]
struct Heading {
    x: f64,
    y: f64,
    z: f64,
    yaw: f32,
    pitch: f32,
}

impl Heading {
    fn advance(&mut self) {
        let flat = cos(f64::from(self.pitch));
        self.x += f64::from(cos(f64::from(self.yaw)) * flat);
        self.y += f64::from(sin(f64::from(self.pitch)));
        self.z += f64::from(sin(f64::from(self.yaw)) * flat);
    }
}

/// A random walk's drift: how fast its heading is turning.
#[derive(Default)]
struct Drift {
    yaw: f32,
    pitch: f32,
}

impl Drift {
    fn wander(&mut self, random: &mut CarverRandom) {
        let mut swing =
            |scale: f32| (random.next_f32() - random.next_f32()) * random.next_f32() * scale;
        self.pitch += swing(2.0);
        self.yaw += swing(4.0);
    }
}

/// The radius of a walk at `step` of `length`: thickest half way.
fn swell(step: i32, length: i32, thickness: f32) -> f64 {
    1.5 + f64::from(sin(f64::from(PI * step as f32 / length as f32)) * thickness)
}

impl<F> Target<'_, F> {
    /// Bound the swell before looking up the sine. Leave one extra column
    /// for the zero-radius case in `ellipsoid`, even for custom multipliers.
    fn outside(&self, at: &Heading, thickness: f32, multiplier: f64) -> bool {
        let limit = 9.0 + (1.5 + f64::from(thickness.abs())) * multiplier.abs();
        let misses = |pos: f64, chunk: i32| (pos - f64::from(chunk * 16 + 8)).abs() > limit;
        misses(at.x, self.chunk.0) || misses(at.z, self.chunk.1)
    }

    /// Whether a walk at `at` could still carve anything in this chunk
    /// with `steps_left` steps to go and swelling to at most `thickness`.
    ///
    /// Fitted to the probe's `reach` dump: the walk's flat distance from the
    /// chunk's middle has to be within the hypotenuse of the steps left and
    /// a margin of the thickness plus 18, compared squared. The margin is
    /// added up in single precision as 2 and then 16: the dump's walks on
    /// the edge between that and the other ways of adding it up all fit
    /// only this one.
    fn within_reach(&self, at: &Heading, steps_left: i32, thickness: f32) -> bool {
        let middle = |corner: i32| f64::from(corner * 16 + 8);
        let (east, south) = (at.x - middle(self.chunk.0), at.z - middle(self.chunk.1));
        let travel = f64::from(steps_left);
        let girth = f64::from(thickness + 2.0 + 16.0);
        east * east + south * south <= travel * travel + girth * girth
    }
}

/// Hands out the cells of an ellipsoid inside the target chunk, column by
/// column along x then z and top down in each, skipping those `skip`
/// rejects. `skip` sees the cell's offset from the centre in radii, and the
/// cell's y.
///
/// From the probe's `ellipsoids` dumps: only columns whose middle lies
/// inside the ellipse are offered (with a zero radius, also those whose
/// offset on one axis is 0/0), each from one above the highest whole y
/// the ellipsoid reaches down to the lowest, kept between the layer above
/// the floor and `target.top`. A cell's vertical offset is taken half a
/// block below its floor, its horizontal ones from the middle of the column.
pub fn ellipsoid<F: FnMut(i32, i32, i32)>(
    target: &mut Target<'_, F>,
    centre: [f64; 3],
    horizontal: f64,
    vertical: f64,
    skip: impl Fn(f64, f64, f64, i32) -> bool,
) {
    let [x, y, z] = centre;
    let (west, north) = (target.chunk.0 * 16, target.chunk.1 * 16);
    // Columns of the chunk that the ellipse's bounding square touches. With
    // a zero radius, the one before them too: where the centre sits mid
    // column on the other axis, the offset there is 0/0, which no test
    // refuses, and the probe shows vanilla offering it. For any other
    // radius that column's middle is outside the ellipse.
    let before = i32::from(horizontal == 0.0);
    let span = |middle: f64, corner: i32| {
        let low = ((middle - horizontal).floor() as i32 - before - corner).max(0);
        let high = ((middle + horizontal).floor() as i32 - corner).min(15);
        low..=high
    };
    let lowest = ((y - vertical).floor() as i32).max(target.bounds.min_y + 1);
    let highest = ((y + vertical).floor() as i32 + 1).min(target.top);
    if lowest > highest {
        return;
    }
    for local_x in span(x, west) {
        let dx = (f64::from(west + local_x) + 0.5 - x) / horizontal;
        for local_z in span(z, north) {
            let dz = (f64::from(north + local_z) + 0.5 - z) / horizontal;
            if dx * dx + dz * dz >= 1.0 {
                continue;
            }
            for cell_y in (lowest..=highest).rev() {
                let dy = (f64::from(cell_y) - 0.5 - y) / vertical;
                if !skip(dx, dy, dz, cell_y) {
                    (target.carve)(local_x, cell_y, local_z);
                }
            }
        }
    }
}

/// Outside the unit ball, or at or below the floor.
fn cave_skip(floor: f64) -> impl Fn(f64, f64, f64, i32) -> bool {
    move |dx, dy, dz, _| dy <= floor || dx * dx + dy * dy + dz * dz >= 1.0
}

/// The part of a cave walk that its branches share.
struct CaveWalk {
    horizontal: f64,
    vertical: f64,
    floor: f64,
    length: i32,
}

impl Cave {
    fn carve<F: FnMut(i32, i32, i32)>(
        &self,
        random: &mut CarverRandom,
        origin: ChunkXZ,
        target: &mut Target<'_, F>,
    ) {
        let count = self.count.sample(random);
        for _ in 0..count {
            let x = f64::from(origin.0 * 16 + random.below(16));
            let y = f64::from(self.y.sample(random, target.bounds));
            let z = f64::from(origin.1 * 16 + random.below(16));
            let horizontal = f64::from(self.horizontal.sample(random));
            let vertical = f64::from(self.vertical.sample(random));
            let floor = f64::from(self.floor.sample(random));
            let mut tunnels = 1;
            if random.below(4) == 0 {
                let squash = f64::from(self.room_vertical.sample(random));
                let size = 1.0 + random.next_f32() * 6.0;
                let radius = swell(1, 2, size);
                ellipsoid(
                    target,
                    [x + 1.0, y, z],
                    radius,
                    radius * squash,
                    cave_skip(floor),
                );
                tunnels += random.below(4);
            }
            for _ in 0..tunnels {
                let yaw = random.next_f32() * (PI * 2.0);
                let pitch = (random.next_f32() - 0.5) / 4.0;
                let mut thickness = self.thickness.sample(random);
                if self.weird_thickness && random.below(10) == 0 {
                    thickness *= random.next_f32() * random.next_f32() * 3.0 + 1.0;
                }
                let length = WALK - random.below(WALK / 4);
                let walk = CaveWalk {
                    horizontal,
                    vertical,
                    floor,
                    length,
                };
                let start_vertical = f64::from(self.start_vertical.sample(random));
                let heading = Heading {
                    x,
                    y,
                    z,
                    yaw,
                    pitch,
                };
                walk.tunnel(
                    random.next_i64(),
                    heading,
                    thickness,
                    0,
                    start_vertical,
                    target,
                );
            }
        }
    }
}

impl CaveWalk {
    fn tunnel<F: FnMut(i32, i32, i32)>(
        &self,
        seed: i64,
        mut at: Heading,
        thickness: f32,
        first: i32,
        squash: f64,
        target: &mut Target<'_, F>,
    ) {
        let random = &mut CarverRandom::new(seed);
        let fork = random.below(self.length / 2) + self.length / 4;
        let sheer = random.below(6) == 0;
        let mut drift = Drift::default();
        for step in first..self.length {
            at.advance();
            at.pitch *= if sheer { 0.92 } else { 0.7 };
            at.pitch += drift.pitch * 0.1;
            at.yaw += drift.yaw * 0.1;
            drift.pitch *= 0.9;
            drift.yaw *= 0.75;
            drift.wander(random);
            if step == fork && thickness > 1.0 {
                for turn in [-PI / 2.0, PI / 2.0] {
                    let seed = random.next_i64();
                    let thickness = random.next_f32() * 0.5 + 0.5;
                    let branch = Heading {
                        yaw: at.yaw + turn,
                        pitch: at.pitch / 3.0,
                        ..at
                    };
                    self.tunnel(seed, branch, thickness, step, 1.0, target);
                }
                return;
            }
            if random.below(4) == 0 {
                continue;
            }
            if !target.within_reach(&at, self.length - step, thickness) {
                return;
            }
            if target.outside(&at, thickness, self.horizontal) {
                continue;
            }
            let radius = swell(step, self.length, thickness);
            ellipsoid(
                target,
                [at.x, at.y, at.z],
                radius * self.horizontal,
                radius * squash * self.vertical,
                cave_skip(self.floor),
            );
        }
    }
}

impl Canyon {
    fn carve<F: FnMut(i32, i32, i32)>(
        &self,
        random: &mut CarverRandom,
        origin: ChunkXZ,
        target: &mut Target<'_, F>,
    ) {
        let x = f64::from(origin.0 * 16 + random.below(16));
        let y = f64::from(self.y.sample(random, target.bounds));
        let z = f64::from(origin.1 * 16 + random.below(16));
        let yaw = random.next_f32() * (PI * 2.0);
        let pitch = self.vertical_rotation.sample(random);
        let y_scale = f64::from(self.y_scale.sample(random));
        let thickness = self.thickness.sample(random);
        let length = (WALK as f32 * self.distance.sample(random)) as i32;
        let seed = random.next_i64();
        self.walk(
            seed,
            Heading {
                x,
                y,
                z,
                yaw,
                pitch,
            },
            thickness,
            length,
            y_scale,
            target,
        );
    }

    fn walk<F: FnMut(i32, i32, i32)>(
        &self,
        seed: i64,
        mut at: Heading,
        thickness: f32,
        length: i32,
        y_scale: f64,
        target: &mut Target<'_, F>,
    ) {
        let random = &mut CarverRandom::new(seed);
        // How much wider the canyon is at each y, changing every few blocks.
        let height = (target.bounds.max_y - target.bounds.min_y + 1) as usize;
        let mut widths = vec![0.0_f32; height];
        let mut width = 0.0;
        for (y, slot) in widths.iter_mut().enumerate() {
            if y == 0 || random.below(self.width_smoothness) == 0 {
                width = 1.0 + random.next_f32() * random.next_f32();
            }
            *slot = width * width;
        }
        let mut drift = Drift::default();
        for step in 0..length {
            let multiplier = f64::from(self.horizontal_factor.sample(random));
            let jitter = f64::from(random.next_f32() * 0.25 + 0.75);
            at.advance();
            at.pitch *= 0.7;
            at.pitch += drift.pitch * 0.05;
            at.yaw += drift.yaw * 0.05;
            drift.pitch *= 0.8;
            drift.yaw *= 0.5;
            drift.wander(random);
            if random.below(4) == 0 {
                continue;
            }
            if !target.within_reach(&at, length - step, thickness) {
                return;
            }
            if target.outside(&at, thickness, multiplier) {
                continue;
            }
            let radius = swell(step, length, thickness);
            let mut vertical = radius * y_scale;
            let horizontal = radius * multiplier;
            let middle = 1.0 - (0.5 - step as f32 / length as f32).abs() * 2.0;
            let factor = self.vertical_default + self.vertical_centre * middle;
            vertical *= f64::from(factor) * jitter;
            let min_y = target.bounds.min_y;
            let skip = |dx: f64, dy: f64, dz: f64, y: i32| {
                let width = widths[(y - min_y - 1) as usize];
                (dx * dx + dz * dz) * f64::from(width) + dy * dy / 6.0 >= 1.0
            };
            ellipsoid(target, [at.x, at.y, at.z], horizontal, vertical, skip);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::OVERWORLD;

    fn probe(file: &str) -> Option<String> {
        let dir = std::env::var("GLOWBERRY_FEATURE_PROBE").ok()?;
        Some(std::fs::read_to_string(format!("{dir}/{file}")).unwrap())
    }

    fn cells(list: &str) -> Vec<(i32, i32, i32)> {
        list.split_whitespace()
            .map(|cell| {
                let mut parts = cell.split(',').map(|n| n.parse().unwrap());
                (
                    parts.next().unwrap(),
                    parts.next().unwrap(),
                    parts.next().unwrap(),
                )
            })
            .collect()
    }

    /// Checks one `reach` line: chunk, position, step, length and thickness.
    fn check_reach(line: &str) {
        let (input, output) = line.split_once(" : ").unwrap();
        let fields: Vec<&str> = input.split(' ').collect();
        if fields.len() < 8 {
            // An older dump that left out the step, length and thickness.
            return;
        }
        let n = |i: usize| fields[i].parse::<f64>().unwrap();
        let target = Target {
            chunk: (n(1) as i32, n(2) as i32),
            bounds: OVERWORLD,
            top: OVERWORLD.max_y,
            carve: &mut |_: i32, _: i32, _: i32| {},
        };
        let at = Heading {
            x: n(3),
            y: 0.0,
            z: n(4),
            yaw: 0.0,
            pitch: 0.0,
        };
        let got = target.within_reach(&at, (n(6) - n(5)) as i32, fields[7].parse().unwrap());
        assert_eq!(got.to_string(), output, "{input}");
    }

    #[test]
    fn ellipsoids_match_vanilla() {
        let Some(text) = probe("ellipsoids.txt") else {
            return;
        };
        for line in text.lines() {
            if line.starts_with("reach ") {
                check_reach(line);
                continue;
            }
            let (input, output) = line.split_once(" :").unwrap();
            let fields: Vec<&str> = input.split(' ').collect();
            let n = |i: usize| fields[i].parse::<f64>().unwrap();
            let chunk = (n(1) as i32, n(2) as i32);
            // `offered` refuses nothing, and lists the y the test was given
            // before each cell.
            let offered = fields[0] == "offered";
            let tested = std::cell::RefCell::new(String::new());
            let mut got = String::new();
            let mut carve = |x, y, z| {
                got.push_str(&tested.take());
                got.push_str(&format!(" {x},{y},{z}"));
            };
            let mut target = Target {
                chunk,
                bounds: OVERWORLD,
                // The probe hands the helper the build limit as its top.
                top: OVERWORLD.max_y,
                carve: &mut carve,
            };
            ellipsoid(
                &mut target,
                [n(3), n(4), n(5)],
                n(6),
                n(7),
                |dx, dy, dz, y| {
                    if offered {
                        tested.borrow_mut().push_str(&format!(" y{y}"));
                        return false;
                    }
                    dx * dx + dy * dy + dz * dz >= 1.0
                },
            );
            assert_eq!(got, output, "{input}");
        }
    }

    /// A zero radius centred mid column: vanilla's probe offered the
    /// columns west and north of it too, since 0/0 passes the unit ball.
    #[test]
    fn zero_radius_offers_undecided_columns() {
        let mut got = Vec::new();
        let mut carve = |x, y, z| got.push((x, y, z));
        let mut target = Target {
            chunk: (0, 0),
            bounds: OVERWORLD,
            top: OVERWORLD.max_y,
            carve: &mut carve,
        };
        ellipsoid(&mut target, [8.5, 64.0, 8.5], 0.0, 1.0, |dx, dy, dz, _| {
            dx * dx + dy * dy + dz * dz >= 1.0
        });
        let column = |x, z| (63..=66).rev().map(move |y| (x, y, z));
        let expected: Vec<_> = column(7, 8)
            .chain(column(8, 7))
            .chain(column(8, 8))
            .collect();
        assert_eq!(got, expected);
    }

    #[test]
    fn zero_radius_tunnel_reaches_back_across_chunk_edge() {
        let walk = CaveWalk {
            horizontal: 0.0,
            vertical: 1.0,
            floor: -1.0,
            length: WALK,
        };
        // The last step centres on (16.5, 8.5), so the west column is
        // still offered in this chunk even though the radius is zero.
        let at = Heading {
            x: 15.5,
            y: 64.0,
            z: 8.5,
            yaw: 0.0,
            pitch: 0.0,
        };
        let mut got = Vec::new();
        let mut target = Target {
            chunk: (0, 0),
            bounds: OVERWORLD,
            top: OVERWORLD.max_y,
            carve: &mut |x, y, z| got.push((x, y, z)),
        };
        walk.tunnel(1, at, 0.0, WALK - 1, 1.0, &mut target);
        assert_eq!(got, [(15, 66, 8), (15, 65, 8), (15, 64, 8)]);
    }

    #[test]
    fn reach_matches_vanilla() {
        let Some(text) = probe("reach.txt") else {
            return;
        };
        text.lines().for_each(check_reach);
    }

    #[test]
    fn carvers_match_vanilla() {
        let data = crate::Worldgen::load().0;
        let mut checked = 0;
        for name in ["cave", "cave_extra_underground", "canyon"] {
            let Some(text) = probe(&format!("carvers_{name}.txt")) else {
                return;
            };
            let carver = Carver::parse(&data["carver"][format!("minecraft:{name}")]);
            for line in text.lines().filter(|l| l.starts_with("carve ")) {
                let (input, output) = line.split_once(" :").unwrap();
                let n: Vec<i64> = input
                    .split(' ')
                    .skip(2)
                    .map(|f| f.parse().unwrap())
                    .collect();
                let mut random = CarverRandom::default();
                random.chunk_seed(n[0], n[1] as i32, n[2] as i32);
                assert!(carver.starts(&mut random));
                let mut got = Vec::new();
                let mut carve = |x, y, z| got.push((x, y, z));
                let mut target = Target {
                    chunk: (n[3] as i32, n[4] as i32),
                    bounds: OVERWORLD,
                    top: OVERWORLD.max_y - 7,
                    carve: &mut carve,
                };
                carver.carve(&mut random, (n[1] as i32, n[2] as i32), &mut target);
                let expected = cells(output);
                if got != expected {
                    let first = got.iter().zip(&expected).position(|(a, b)| a != b);
                    panic!(
                        "{input}: {} cells against {}, first difference at {first:?}",
                        got.len(),
                        expected.len()
                    );
                }
                checked += 1;
            }
        }
        assert!(checked > 100);
    }
}
