//! Selectors that go through sections against a scan of every entity.
use glowberry_data::Aabb;
use glowberry_nbt::Compound;

use super::*;
use crate::{
    checks::{Checked, compare, smaller},
    entity::{Slot, saved::summoned},
    game::{entity_chunks::tests::load, tests::*},
};

/// Chunks beside the origin and in the corners of the world.
const CHUNKS: [[i32; 2]; 6] = [
    [0, 0],
    [-1, -1],
    [-1, 0],
    [1_874_999, -1_875_000],
    [-1_875_000, 1_874_999],
    [-1_875_000, -1_875_000],
];
/// Beyond this a section's key has no room for its height.
const HIGHEST: f64 = 8_388_607.0;

#[derive(Clone, Copy, Debug)]
enum Step {
    /// A marker if it has no size.
    Summon {
        at: [f64; 3],
        size: [f32; 2],
    },
    /// The number counts through whatever there is.
    Move {
        which: usize,
        to: [f64; 3],
    },
    /// It stays in its section until the next sweep.
    Discard(usize),
    Sweep,
    Walk {
        player: usize,
        to: [f64; 3],
    },
    Select(Search),
}

#[derive(Clone, Copy, Debug)]
struct Search {
    players: bool,
    from: [f64; 3],
    reach: [Option<f64>; 3],
    distance: Option<(f64, Option<f64>)>,
    order: &'static str,
    limit: Option<usize>,
}

impl Search {
    fn text(&self) -> String {
        let mut options = vec![format!("sort={}", self.order)];
        for (axis, from) in ["x", "y", "z"].into_iter().zip(self.from) {
            options.push(format!("{axis}={from}"));
        }
        for (axis, reach) in ["dx", "dy", "dz"].into_iter().zip(self.reach) {
            options.extend(reach.map(|reach| format!("{axis}={reach}")));
        }
        if let Some((min, max)) = self.distance {
            let max = max.map(|max| max.to_string()).unwrap_or_default();
            options.push(format!("distance={min}..{max}"));
        }
        options.extend(self.limit.map(|limit| format!("limit={limit}")));
        let kind = if self.players { 'a' } else { 'e' };
        format!("@{kind}[{}]", options.join(","))
    }

    fn volume(&self) -> Option<Aabb> {
        self.reach.iter().any(Option::is_some).then(|| {
            let reach = self.reach.map(Option::unwrap_or_default);
            Aabb {
                min: std::array::from_fn(|i| self.from[i] + reach[i].min(0.0)),
                max: std::array::from_fn(|i| self.from[i] + reach[i].max(0.0) + 1.0),
            }
        })
    }

    /// The sections vanilla goes through: two blocks further to each side of
    /// the box or the longest distance, four down and none up.
    fn near(&self, at: [f64; 3]) -> bool {
        let far = self.distance.and_then(|(_, max)| max);
        let area = self.volume().or_else(|| {
            far.map(|far| Aabb {
                min: self.from.map(|n| n - far),
                max: self.from.map(|n| n + far),
            })
        });
        let section = |n: f64| (n / 16.0).floor();
        area.is_none_or(|area| {
            (0..3).all(|i| {
                let [below, above] = if i == 1 { [4.0, 0.0] } else { [2.0; 2] };
                (section(area.min[i] - below)..=section(area.max[i] + above))
                    .contains(&section(at[i]))
            })
        })
    }

    fn off(&self, at: [f64; 3]) -> f64 {
        (0..3).map(|i| (at[i] - self.from[i]).powi(2)).sum()
    }
}

/// Somebody a search could find, and when they came to their section.
struct Known {
    name: String,
    slot: Option<Slot>,
    at: [f64; 3],
    volume: Aabb,
    arrived: usize,
    gone: bool,
}

/// Looks at everybody there is.
fn scan(search: &Search, known: &[Known], game: &Game) -> Vec<String> {
    let volume = search.volume();
    let mut found: Vec<_> = (known.iter())
        .filter(|one| {
            let off = search.off(one.at).sqrt();
            let [x, _, z] = one.at;
            let here = one.slot.is_none()
                || game.world.loaded(ChunkPos::containing(x, z)).is_some() && !one.gone;
            here && (one.slot.is_none() || !search.players)
                && (search.players || search.near(one.at))
                && (search.distance)
                    .is_none_or(|(min, max)| off >= min && max.is_none_or(|max| off <= max))
                && volume.is_none_or(|volume| {
                    (0..3).all(|i| {
                        one.volume.min[i] < volume.max[i] && one.volume.max[i] > volume.min[i]
                    })
                })
        })
        .collect();
    // West to east. Vanilla's keys put the sections north of the origin and
    // below it last. Whoever came to a section first is first in it.
    let bounded = volume.is_some() || matches!(search.distance, Some((_, Some(_))));
    if bounded && !search.players {
        let key = |one: &Known| {
            let [x, y, z] = one.at.map(|n| (n / 16.0).floor());
            (x as i64, z < 0.0, z as i64, y < 0.0, y as i64)
        };
        found.sort_by_key(|one| (key(one), one.slot.is_some(), one.arrived));
    }
    match search.order {
        "nearest" => found.sort_by(|a, b| search.off(a.at).total_cmp(&search.off(b.at))),
        "furthest" => found.sort_by(|a, b| search.off(b.at).total_cmp(&search.off(a.at))),
        _ => {}
    }
    (found.into_iter())
        .take(search.limit.unwrap_or(usize::MAX))
        .map(|one| one.name.clone())
        .collect()
}

/// On the edge of a section, just short of it or somewhere inside.
fn edge(rng: &mut Rng) -> f64 {
    let section = rng.between(-2, 2) as f64 * 16.0;
    section + [0.0, -0.001, 0.5, rng.between_f64(0.0, 16.0)][rng.below(4) as usize]
}

fn place(rng: &mut Rng) -> [f64; 3] {
    // Mostly by the origin, so that there is something to find.
    let chunk = match rng.below(3) {
        0 => CHUNKS[rng.below(CHUNKS.len() as u32) as usize],
        _ => CHUNKS[rng.below(3) as usize],
    };
    let across = |chunk: i32, rng: &mut Rng| match rng.below(8) {
        0 => f64::from(chunk) * 16.0 + edge(rng),
        _ => f64::from(chunk) * 16.0 + edge(rng).rem_euclid(16.0),
    };
    let level = match rng.below(10) {
        0 => HIGHEST,
        1 => -HIGHEST,
        2 => 1e6,
        _ => 64.0,
    };
    let y = (level + edge(rng)).clamp(-HIGHEST, HIGHEST);
    [across(chunk[0], rng), y, across(chunk[1], rng)]
}

fn draw(rng: &mut Rng) -> Vec<Step> {
    let far = |rng: &mut Rng| match rng.below(8) {
        0 => 0.0,
        1 => 1e5,
        2 => 6e7,
        3 => 1e11,
        4 => 1e300,
        _ => rng.between_f64(0.0, 40.0),
    };
    let count = 10 + rng.below(50);
    (0..count)
        .map(|_| match rng.below(20) {
            0..6 => Step::Summon {
                at: place(rng),
                size: match rng.below(3) {
                    0 => [0.0; 2],
                    1 => [1.0; 2],
                    _ => [rng.below(60) as f32, rng.below(60) as f32],
                },
            },
            6..8 => Step::Move {
                which: rng.below(64) as usize,
                to: place(rng),
            },
            8 => Step::Discard(rng.below(64) as usize),
            9 => Step::Sweep,
            10 => Step::Walk {
                player: rng.below(2) as usize,
                to: place(rng),
            },
            _ => {
                let from = place(rng);
                let boxed = rng.below(3) > 0;
                let mut reach = [None; 3];
                for reach in &mut reach {
                    let way = if rng.below(2) == 0 { 1.0 } else { -1.0 };
                    *reach = (boxed && rng.below(4) > 0).then(|| way * far(rng));
                }
                let distance = (!boxed || rng.below(4) == 0).then(|| {
                    let min = [0.0, far(rng)][rng.below(2) as usize];
                    let max = (rng.below(5) > 0).then(|| min + far(rng));
                    (min, max)
                });
                Step::Select(Search {
                    players: rng.below(8) == 0,
                    from,
                    reach,
                    distance,
                    order: ["arbitrary", "nearest", "furthest"][rng.below(3) as usize],
                    limit: (rng.below(4) == 0).then(|| 1 + rng.below(4) as usize),
                })
            }
        })
        .collect()
}

fn simpler(step: &Step) -> Vec<Step> {
    let mut steps = Vec::new();
    // One axis at a time, to the middle of a block or nothing at all.
    let nearer = |at: [f64; 3]| {
        (0..3).flat_map(move |i| {
            smaller(at[i]).map(move |n| {
                let mut at = at;
                at[i] = n;
                at
            })
        })
    };
    match *step {
        Step::Summon { at, size } => {
            if size != [0.0; 2] {
                steps.push(Step::Summon { at, size: [0.0; 2] });
            }
            steps.extend(nearer(at).map(|at| Step::Summon { at, size }));
        }
        Step::Move { which, to } => {
            steps.extend(nearer(to).map(|to| Step::Move { which, to }));
        }
        Step::Walk { player, to } => {
            steps.extend(nearer(to).map(|to| Step::Walk { player, to }));
        }
        Step::Select(search) => {
            let mut other = |change: &dyn Fn(&mut Search)| {
                let mut search = search;
                change(&mut search);
                steps.push(Step::Select(search));
            };
            if search.limit.is_some() {
                other(&|search| search.limit = None);
            }
            if search.order != "arbitrary" {
                other(&|search| search.order = "arbitrary");
            }
            if search.distance.is_some() {
                other(&|search| search.distance = None);
            }
            for i in 0..3 {
                let Some(reach) = search.reach[i] else {
                    continue;
                };
                other(&|search| search.reach[i] = None);
                for reach in smaller(reach) {
                    other(&|search| search.reach[i] = Some(reach));
                }
            }
            for from in nearer(search.from) {
                other(&|search| search.from = from);
            }
        }
        Step::Discard(_) | Step::Sweep => {}
    }
    steps
}

fn run(replay: &mut Replay, steps: &[Step]) -> Checked {
    let game = &mut replay.game;
    game.entities.remove_where(|_, _| true);
    let mut known = Vec::new();
    for player in &mut game.players {
        player.position = [8.5, 80.0, 5.5];
        known.push(Known {
            name: player.name.clone(),
            slot: None,
            at: player.position,
            volume: player.hitbox(),
            arrived: 0,
            gone: false,
        });
    }
    let players = known.len();
    let section = |at: [f64; 3]| at.map(|n| (n / 16.0).floor());
    for (now, &step) in (1..).zip(steps) {
        let there = known.len() - players;
        match step {
            Step::Summon { at, size } => {
                let (kind, mut nbt) = match size {
                    [0.0, 0.0] => ("minecraft:marker", Compound::new()),
                    [width, height] => (
                        "minecraft:interaction",
                        Compound::new().with("width", width).with("height", height),
                    ),
                };
                let mobs = game.world.mob_registry();
                let entity = summoned(kind, at, now as u128, &mut nbt, mobs).unwrap();
                let slot = game.install_entity(entity, now as i32);
                known.push(Known {
                    name: now.to_string(),
                    slot: Some(slot),
                    at,
                    volume: game.entities.volume(slot),
                    arrived: now,
                    gone: false,
                });
            }
            Step::Move { which, to } if there > 0 => {
                let one = &mut known[players + which % there];
                let slot = one.slot.unwrap();
                game.entities.put(slot, to);
                if section(one.at) != section(to) {
                    one.arrived = now;
                }
                one.at = to;
                one.volume = game.entities.volume(slot);
            }
            Step::Discard(which) if there > 0 => {
                let one = &mut known[players + which % there];
                game.entities.discard(one.slot.unwrap());
                one.gone = true;
            }
            Step::Sweep => {
                game.entities.sweep();
                known.retain(|one| !one.gone);
            }
            Step::Walk { player, to } => {
                let one = &mut known[player];
                game.players[player].position = to;
                one.at = to;
                one.volume = game.players[player].hitbox();
            }
            Step::Select(search) => {
                let text = search.text();
                let found = probe_select(game, None, [0.0; 3], &text)?;
                let ours: Vec<_> = (found.into_iter())
                    .map(|found| found.unwrap_or_else(|id| id.to_string()))
                    .collect();
                let want = scan(&search, &known, game);
                if ours != want {
                    return Err(format!("{text} found {ours:?}, not {want:?}"));
                }
            }
            Step::Move { .. } | Step::Discard(_) => {}
        }
    }
    Ok(())
}

#[test]
fn selectors_match_a_scan_of_everything() {
    let mut replay = Replay::new();
    for [x, z] in CHUNKS {
        load(&mut replay.game, ChunkPos { x, z });
    }
    compare(0..1000, draw, simpler, |steps| run(&mut replay, steps));
}
