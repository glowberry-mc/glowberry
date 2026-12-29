//! Replays of `tools/dragon-probe/run.sh <directory> flight`.

use super::*;

const SPOT: [f64; 3] = [0.5, 65., 0.5];

fn trace(name: &str, mode: &str) -> Option<String> {
    let folder = std::env::var("GLOWBERRY_DRAGON_TRACE").ok()?;
    Some(std::fs::read_to_string(format!("{folder}/{name}/{mode}.txt")).unwrap())
}

fn points() -> Waypoints {
    let text = trace("routes", "routes").unwrap();
    let mut points = Waypoints::over(|_, _| 0);
    for line in text.lines().filter(|l| l.starts_with("route ")).take(576) {
        let row: Vec<&str> = line.split(' ').collect();
        points.set(row[1].parse().unwrap(), coords(row[3])[1] as i32);
    }
    points
}

fn coords(text: &str) -> [f64; 3] {
    let mut parts = text.split(',').map(|v| v.parse().unwrap());
    std::array::from_fn(|_| parts.next().unwrap())
}

/// A line of what the probe says of a dragon before each of its ticks.
struct State {
    phase: Phase,
    pose: Pose,
    spin: f32,
    blocked: bool,
    target: Option<[f64; 3]>,
}

fn state(row: &[&str]) -> State {
    let three = |at: usize| std::array::from_fn(|i| row[at + i].parse().unwrap());
    let yaw = row[7].parse().unwrap();
    State {
        phase: Phase::from_id(row[0].parse().unwrap()).unwrap(),
        pose: Pose {
            pos: three(1),
            vel: three(4),
            yaw,
            head_yaw: yaw,
        },
        spin: row[9].parse().unwrap(),
        blocked: row[10] == "true",
        target: (row[12] != "-").then(|| three(12)),
    }
}

fn close(ours: &[f64], theirs: &[f64], slack: f64) -> bool {
    ours.iter().zip(theirs).all(|(a, b)| (a - b).abs() <= slack)
}

fn quarry(pos: [f64; 3]) -> [Quarry; 1] {
    [Quarry { id: 1, pos }]
}

/// Flies each recorded tick from vanilla's state before it, towards the target
/// it had after it.
#[test]
fn flight_matches_vanilla() {
    if trace("routes", "routes").is_none() {
        return;
    }
    for name in ["flight", "hover", "parts"] {
        let text = trace(name, name).unwrap();
        let mut dragon = woken();
        let mut last: Option<State> = None;
        let mut settled = 0;
        let (mut flown, mut shapes) = (0, 0);
        for line in text.lines() {
            let mut row: Vec<&str> = line.split_whitespace().collect();
            if row[0].parse::<u32>().is_err() {
                continue;
            }
            if row[1] == "dragon" {
                row.remove(1);
            }
            if row[1] == "parts" {
                let Some(now) = last.as_ref().filter(|_| settled > TRAIL) else {
                    continue;
                };
                let theirs: Vec<f64> = row[2..].iter().map(|v| v.parse().unwrap()).collect();
                let ours = dragon.parts(&now.pose);
                let ours: Vec<f64> = ours.iter().flat_map(|b| [b.min, b.max]).flatten().collect();
                assert!(close(&ours, &theirs, 6e-4), "{line}\n{ours:?}");
                shapes += 1;
                continue;
            }
            let now = state(&row[1..]);
            if let Some(before) = last {
                let mut pose = before.pose;
                dragon.phase = now.phase;
                dragon.spin = before.spin;
                dragon.blocked = before.blocked;
                dragon.target = now.target;
                let steering = if before.phase == Phase::Circling && now.phase == Phase::Landing {
                    assert!(now.target.is_none(), "{line}");
                    dragon.target = Some([14, 15, 16].map(|i| row[i].parse().unwrap()));
                    Phase::Approaching
                } else {
                    now.phase
                };
                dragon.fly(&mut pose, steering);
                settled += 1;
                // The probe gives one that hovers a push halfway.
                if !(name == "hover" && row[0] == "200") {
                    assert!(close(&pose.pos, &now.pose.pos, 1e-5), "{line}\n{pose:?}");
                    assert!(close(&pose.vel, &now.pose.vel, 1e-5), "{line}\n{pose:?}");
                    let turn = wrap(pose.yaw - now.pose.yaw) + dragon.spin - now.spin;
                    assert!(turn.abs() < 1e-3, "{line}\n{pose:?} {}", dragon.spin);
                    flown += 1;
                }
                dragon.spin = now.spin;
            }
            last = Some(now);
        }
        assert!(flown > 300 && (shapes > 1000 || name != "parts"), "{name}");
    }
}

#[test]
fn a_circling_dragon_chooses_its_next_phase_at_the_waypoint() {
    // First two rounds from the four-crystal choices plot, starting clockwise.
    let points = Waypoints::over(|_, _| 0);
    let scene = Scene {
        crystals: 4,
        points: &points,
        perch: SPOT,
        players: &quarry([40.5, 66., 0.5]),
        sight: true,
    };
    for (seed, expected) in [(0, Phase::Approaching), (7919, Phase::Strafing)] {
        let mut dragon = Dragon::default();
        dragon.wake(|| seed);
        dragon.enter(Phase::Circling);
        dragon.clockwise[0] = true;
        let mut pose = resting(points.at(0).map(f64::from));
        for _ in 0..3 {
            dragon.follow_phase(&mut pose, &scene);
            assert_eq!(dragon.phase, Phase::Circling);
            pose.pos = dragon.target.unwrap();
        }
        dragon.follow_phase(&mut pose, &scene);
        assert_eq!(dragon.phase, expected);
    }
}

/// Puts the dragon on a waypoint and moves it to each new target.
#[test]
fn choices_match_vanilla() {
    if trace("routes", "routes").is_none() {
        return;
    }
    let points = points();
    for (name, crystals, player) in [
        ("choices-10", 10, None),
        ("choices-4", 4, Some([40.5, 66., 0.5])),
        ("choices-0", 0, Some([80.5, 66., 0.5])),
    ] {
        let players = player.map(quarry);
        let scene = Scene {
            crystals,
            points: &points,
            perch: SPOT,
            players: players.as_ref().map_or(&[], |p| p.as_slice()),
            sight: true,
        };
        let mut dragon = woken();
        let mut checked = 0;
        for line in trace(name, "choices").unwrap().lines() {
            let row: Vec<&str> = line.split(' ').collect();
            if row[0] != "choice" {
                continue;
            }
            let [node, round]: [i64; 2] = [1, 2].map(|i| row[i].parse().unwrap());
            if checked == 0 {
                // Both starting seeds keep the initial direction. From the
                // easternmost node the next waypoint tells us which it was.
                assert_eq!((node, round), (if crystals == 0 { 12 } else { 0 }, 0));
                dragon.clockwise[0] = coords(row[3].strip_prefix("0:").unwrap())[2] > 0.;
            }
            dragon.enter(Phase::Hovering);
            dragon.enter(Phase::Circling);
            dragon.dice = Some(Legacy::new(round * 7919 + node));
            let mut pose = resting(points.at(node as usize).map(f64::from));
            for leg in &row[3..row.len() - 1] {
                dragon.follow_phase(&mut pose, &scene);
                compare(&dragon, leg, line);
                if let Some(target) = dragon.target {
                    pose.pos = target;
                }
            }
            let next: i64 = row[row.len() - 1].parse().unwrap();
            assert_eq!(dragon.dice.as_mut().unwrap().next_long(), next, "{line}");
            checked += 1;
        }
        assert!(checked >= 1200, "{name}: {checked}");
    }
}

#[test]
fn turns_match_vanilla() {
    if trace("routes", "routes").is_none() {
        return;
    }
    let points = points();
    for (name, crystals, player) in [
        ("turns-10", 10, [30.5, 66., 0.5]),
        ("turns-0", 0, [-20.5, 66., 35.5]),
    ] {
        let players = quarry(player);
        let scene = Scene {
            crystals,
            points: &points,
            perch: SPOT,
            players: &players,
            sight: false,
        };
        let mut dragon = woken();
        for line in trace(name, "turns").unwrap().lines() {
            let row: Vec<&str> = line.split(' ').collect();
            if row[0] != "turn" {
                continue;
            }
            let [phase, node, round]: [i64; 3] = [1, 2, 3].map(|i| row[i].parse().unwrap());
            dragon.enter(Phase::Hovering);
            let mut pose = resting(points.at(node as usize).map(f64::from));
            pose.yaw = round as f32 * 60.;
            pose.head_yaw = f32::NAN;
            let phase = Phase::from_id(phase as i32).unwrap();
            if phase == Phase::Leaving {
                continue;
            }
            if phase == Phase::Strafing {
                dragon.strafe(players[0], pose.pos, &points, crystals);
            } else {
                dragon.enter(phase);
            }
            dragon.dice = Some(Legacy::new(round * 7919 + node));
            for (i, leg) in row[4..].iter().enumerate() {
                // The first height was drawn before the dice were set.
                if phase == Phase::Strafing
                    && i == 0
                    && let Some(target) = &mut dragon.target
                    && target[1] != (player[1] - 0.6)
                {
                    let theirs = coords(leg.split_once(':').unwrap().1);
                    if (theirs[0], theirs[2]) == (target[0], target[2]) {
                        target[1] = theirs[1];
                    }
                }
                dragon.follow_phase(&mut pose, &scene);
                if phase == Phase::Strafing && *leg == "0:-" {
                    // The probe doesn't say when it had the player in sight,
                    // and it takes five looks to fire.
                    assert!(i >= 4, "{line}");
                    break;
                }
                compare(&dragon, leg, line);
                if let Some(target) = dragon.target {
                    pose.pos = target;
                }
            }
        }
    }
}

#[test]
fn leaving_matches_vanilla() {
    if trace("routes", "routes").is_none() {
        return;
    }
    let points = points();
    for (name, crystals) in [("leave-10", 10), ("leave-0", 0)] {
        let scene = Scene {
            crystals,
            points: &points,
            perch: SPOT,
            players: &[],
            sight: false,
        };
        let mut checked = 0;
        for line in trace(name, "leave").unwrap().lines() {
            let row: Vec<&str> = line.split_whitespace().collect();
            if row[0] != "leave" {
                continue;
            }
            let mut pose = resting(std::array::from_fn(|i| row[1 + i].parse().unwrap()));
            pose.head_yaw = row[4].parse().unwrap();
            let mut dragon = Dragon {
                phase: Phase::Leaving,
                ..woken()
            };
            dragon.follow_phase(&mut pose, &scene);
            assert_eq!(
                dragon.phase as i32,
                row[8].parse::<i32>().unwrap(),
                "{line}"
            );
            let ours = dragon.target.map(|[x, _, z]| [x, z]);
            let theirs = (row[9] != "-").then(|| [9, 11].map(|i| row[i].parse().unwrap()));
            assert_eq!(ours, theirs, "{line}");
            checked += 1;
        }
        assert!(checked > 300, "{name}");
    }
}

/// Follows whole recordings through every phase. Chance alone decides what it
/// does next on the wing, so there the replay takes vanilla's word for it.
#[test]
fn phases_match_vanilla() {
    if trace("routes", "routes").is_none() {
        return;
    }
    let points = points();
    let mut seen = [0; 11];
    for (name, players) in [("flight", None), ("meet", Some([10.5, 66., 0.5]))] {
        let players = players.map(quarry);
        let scene = Scene {
            crystals: 10,
            points: &points,
            perch: SPOT,
            players: players.as_ref().map_or(&[], |p| p.as_slice()),
            sight: false,
        };
        let mut dragon = woken();
        let mut last: Option<State> = None;
        let mut known = false;
        for line in trace(name, name).unwrap().lines() {
            let mut row: Vec<&str> = line.split_whitespace().collect();
            if row[1] == "dragon" {
                row.remove(1);
            }
            if row[1].parse::<u8>().is_err() {
                continue;
            }
            let now = state(&row[1..]);
            if let Some(before) = last {
                let mut pose = before.pose;
                let wings = [Phase::Circling, Phase::Strafing, Phase::Approaching];
                if wings.contains(&before.phase) {
                    known = false;
                }
                if matches!(before.phase, Phase::Circling | Phase::Approaching)
                    && now.phase == Phase::Landing
                {
                    known = true;
                    dragon.enter(Phase::Approaching);
                    dragon.enter(Phase::Landing);
                } else if known {
                    dragon.think(&mut pose, &scene);
                    if dragon.phase == Phase::Circling {
                        assert_eq!(now.phase, Phase::Circling, "{line}");
                    } else {
                        assert_eq!(dragon.phase, now.phase, "{name}: {line}");
                        // Its choice of waypoint draws a height.
                        if now.phase == Phase::Leaving {
                            dragon.target = now.target;
                        } else if now.phase.perched() {
                            let turned = wrap(pose.yaw - now.pose.yaw);
                            assert!(turned.abs() < 2e-3, "{line}\n{pose:?}");
                        } else {
                            assert_eq!(dragon.target, now.target, "{line}");
                        }
                        seen[now.phase as usize] += 1;
                    }
                }
                let mut start = Pose {
                    pos: before.pose.pos,
                    yaw: before.pose.yaw,
                    ..now.pose
                };
                dragon.fly(&mut start, dragon.phase);
                dragon.spin = now.spin;
                dragon.arrange(&now.pose);
            }
            last = Some(now);
        }
    }
    for phase in [
        Phase::Landing,
        Phase::Leaving,
        Phase::Breathing,
        Phase::Watching,
        Phase::Roaring,
    ] {
        assert!(seen[phase as usize] > 50, "{phase:?}: {seen:?}");
    }
}

fn woken() -> Dragon {
    let mut dragon = Dragon::default();
    dragon.wake(|| 0);
    dragon
}

fn resting(pos: [f64; 3]) -> Pose {
    Pose {
        pos,
        vel: [0.; 3],
        yaw: 0.,
        head_yaw: 0.,
    }
}

/// Checks a `phase:x,y,z` of the recording.
fn compare(dragon: &Dragon, leg: &str, line: &str) {
    let (phase, target) = leg.split_once(':').unwrap();
    assert_eq!(dragon.phase as i32, phase.parse::<i32>().unwrap(), "{line}");
    // One that sets off to strafe draws its first height at once.
    match (dragon.target, target) {
        (None, "-") => {}
        (Some(ours), text) if text != "-" => {
            assert!(close(&ours, &coords(text), 2e-3), "{leg} {ours:?}\n{line}");
        }
        (ours, _) => panic!("{leg} {ours:?}\n{line}"),
    }
}

#[test]
fn a_new_dragon_is_all_in_one_place() {
    let mut dragon = Dragon::default();
    let mut pose = resting([0., 128., 0.]);
    dragon.fly(&mut pose, dragon.phase);
    let parts = dragon.parts(&pose);
    assert!(
        parts
            .iter()
            .all(|part| part.min.iter().all(|v| v.is_finite()))
    );
    assert_eq!(parts[BODY].min[1], 128.);
}
