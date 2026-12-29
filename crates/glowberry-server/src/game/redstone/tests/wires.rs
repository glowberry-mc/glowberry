//! Only random choices come from the recording. Each six-way fan has one
//! frame, so the remaining calls (including nested work) must agree with it.
use super::*;
use glowberry_block_updates::block::{
    fluid::NOTIFY_ORDER,
    orientation::{Frame, Start},
    relative,
};

use std::{cell::RefCell, collections::VecDeque};

#[derive(Default)]
struct Choices {
    calls: VecDeque<(BlockPos, BlockId, u8)>,
    dust: VecDeque<(BlockPos, u8)>,
}

thread_local! {
    static CHOICES: RefCell<Choices> = RefCell::default();
}

pub(crate) fn next_call() {
    CHOICES.with_borrow_mut(|c| {
        c.calls.pop_front();
    });
}

pub(crate) fn next_wire() {
    CHOICES.with_borrow_mut(|c| {
        c.dust.pop_front();
    });
}

pub(crate) fn choose(pos: BlockPos, source: BlockId, start: Start) -> u8 {
    CHOICES.with_borrow(|c| match start {
        Start::Output(_) => c.calls.front().map_or(0, |r| r.2 / 2),
        Start::Wire => {
            // A replacement reports its own orientation. A broken junction
            // only reports surviving arms, in a subsequence of the four-way walk.
            if let Some(&(at, index)) = c.dust.front()
                && at == pos
            {
                return index / 2;
            }
            let ring: Vec<_> = c
                .dust
                .iter()
                .take_while(|(at, _)| {
                    at.x.abs_diff(pos.x) + at.z.abs_diff(pos.z) == 1 && at.y.abs_diff(pos.y) <= 1
                })
                .map(|(_, index)| *index)
                .collect();
            [
                [10, 8, 12, 14],
                [8, 10, 14, 12],
                [14, 12, 10, 8],
                [12, 14, 8, 10],
            ]
            .iter()
            .position(|order| {
                let mut sides = order.iter();
                ring.iter().all(|i| sides.any(|side| side == i))
            })
            .map_or(4, |index| 4 + index as u8)
        }
        Start::Around(skip) => {
            let mut candidates = (1_u32 << 24) - 1;
            let mut calls = c.calls.iter();
            for side in NOTIFY_ORDER {
                if Some(side) == skip {
                    continue;
                }
                let at = relative(pos, side);
                let Some(&(_, _, index)) = calls.find(|&&(p, s, _)| p == at && s == source) else {
                    continue;
                };
                let mut left = candidates;
                while left != 0 {
                    let i = left.trailing_zeros();
                    left &= left - 1;
                    if Frame::from_roll(i as u8).turn(side).index() != index {
                        candidates &= !(1 << i);
                    }
                }
                if candidates.count_ones() <= 1 {
                    break;
                }
            }
            if candidates == 0 {
                0
            } else {
                candidates.trailing_zeros() as u8
            }
        }
    })
}

/// A support break scatters a single drop. Use its first two free-flight
/// samples as the random launch so a rebuilt hopper can catch it or miss.
/// The replay still checks the stack and every tick it exists.
pub(super) fn scatter<'a>(
    layout: &Layout<'_>,
    lines: impl Iterator<Item = &'a str>,
) -> Option<(i32, [f64; 3], [f64; 3])> {
    let mut samples = lines
        .take_while(|l| l.split_once(' ').unwrap().0 == layout.name)
        .filter_map(|l| {
            let (prefix, item) = l.split_once(" n item ")?;
            let tick = prefix.split_once(' ')?.1.parse::<i32>().unwrap();
            let mut xyz = item.split_whitespace().map(|x| x.parse::<f64>().unwrap());
            Some((
                tick,
                [xyz.next()?, xyz.next()? + f64::from(layout.y), xyz.next()?],
            ))
        });
    let (tick, first) = samples.next()?;
    let (next, second) = samples.next()?;
    assert_eq!(next, tick + 1);
    let mut velocity = std::array::from_fn(|axis| second[axis] - first[axis]);
    velocity[1] += 0.04;
    Some((tick, first, velocity))
}

pub(super) fn begin<'a>(lines: impl Iterator<Item = &'a str>, y: i32) {
    CHOICES.with_borrow_mut(|c| {
        c.calls.clear();
        c.dust.clear();
        for line in lines {
            let mut fields = line.split_whitespace().skip(2);
            let kind = fields.next().unwrap();
            if !matches!(kind, "n" | "orientation") {
                continue;
            }
            let point = fields.next().unwrap();
            if !point.contains(',') {
                continue;
            }
            let mut xyz = point.split(',').map(|s| s.parse::<i32>().unwrap());
            let pos = BlockPos::new(
                xyz.next().unwrap(),
                y + xyz.next().unwrap(),
                xyz.next().unwrap(),
            );
            if kind == "n" {
                let source = BlockId::from_name(fields.next().unwrap()).unwrap();
                c.calls
                    .push_back((pos, source, fields.next().unwrap().parse().unwrap_or(255)));
            } else {
                c.dust
                    .push_back((pos, fields.next().unwrap().parse().unwrap()));
            }
        }
    });
}

#[test]
fn experimental_wire_traces() {
    let Some(path) = std::env::var_os("GLOWBERRY_WIRE_TRACE") else {
        return;
    };
    let expected = fs::read_to_string(path).unwrap();
    let layouts =
        fs::read_to_string(std::env::var_os("GLOWBERRY_REDSTONE_LAYOUTS").unwrap()).unwrap();
    let layouts = parse(&layouts);
    assert!(!layouts.is_empty() && !expected.is_empty());
    let actual = run_with_wires(&layouts, Some(&expected));
    if let Some(path) = std::env::var_os("GLOWBERRY_REDSTONE_ACTUAL") {
        fs::write(path, &actual).unwrap();
    }
    let mut failed = Vec::new();
    let mut a = actual.lines().peekable();
    let mut e = expected.lines().peekable();
    for plot in &layouts {
        let case = format!("{} ", plot.name);
        let mut n = 0;
        let mut mismatch = false;
        loop {
            let pair = (
                e.next_if(|l| l.starts_with(&case)),
                a.next_if(|l| l.starts_with(&case)),
            );
            if pair == (None, None) {
                break;
            }
            n += 1;
            if !mismatch && !same(pair) {
                failed.push(format!("{} line {n} {pair:?}", plot.name));
                mismatch = true;
            }
        }
        assert_ne!(n, 0);
    }
    assert!(e.next().is_none() && a.next().is_none());
    eprintln!(
        "{} of {} experimental layouts match",
        layouts.len() - failed.len(),
        layouts.len()
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

fn same(pair: (Option<&str>, Option<&str>)) -> bool {
    let (Some(a), Some(b)) = pair else {
        return false;
    };
    if a == b {
        return true;
    }
    if let (Some((case, x)), Some((other, y))) =
        (a.split_once(" n item "), b.split_once(" n item "))
    {
        return case == other
            && x.split_whitespace()
                .skip(3)
                .eq(y.split_whitespace().skip(3));
    }
    sound(a) == sound(b)
}

fn sound(line: &str) -> &str {
    // Door and piston pitch is drawn afresh on every recording.
    if let Some((_, sound)) = line.split_once(" p ")
        && ["block.piston.", "block.iron_door.", "block.iron_trapdoor."]
            .iter()
            .any(|prefix| sound.starts_with(prefix))
    {
        line.rsplit_once(' ').unwrap().0
    } else {
        line
    }
}

/// Recompute from cold after each edit. A full scan per unit of signal
/// strength needs no discovery order, cached power or special falling pass.
#[test]
fn experimental_dust_grid() {
    use glowberry_block_updates::{Pos, Sim};
    use glowberry_data::property::POWER;
    const WIDTH: usize = 6;
    const N: usize = WIDTH * WIDTH;
    crate::checks::compare(
        0..24,
        |rng| {
            (0..48)
                .map(|_| (rng.below(N as u32) as usize, rng.below(2) == 0))
                .collect()
        },
        |_| Vec::new(),
        |steps| {
            let at = |i: usize, y| Pos::new(1 + (i % WIDTH) as i32, y, 1 + (i / WIDTH) as i32);
            let mut sim = Sim::experimental_redstone(Pos::new(0, 0, 0), Pos::new(7, 3, 7));
            sim.fill(at(0, 0), at(N - 1, 0), "stone").unwrap();
            let mut dust = [true; N];
            let mut source = [false; N];
            for i in 0..N {
                sim.place(at(i, 1), "redstone_wire").unwrap();
            }
            for &(i, input) in steps {
                if input {
                    source[i] = !source[i];
                    sim.set(at(i, 2), if source[i] { "redstone_block" } else { "air" })
                        .unwrap();
                } else {
                    dust[i] = !dust[i];
                    if dust[i] {
                        sim.place(at(i, 1), "redstone_wire").unwrap();
                    } else {
                        sim.set(at(i, 1), "air").unwrap();
                    }
                }
                let mut power = [0_u8; N];
                for _ in 0..15 {
                    let last = power;
                    for j in 0..N {
                        if !dust[j] {
                            continue;
                        }
                        if source[j] {
                            power[j] = 15;
                            continue;
                        }
                        let mut best = 0;
                        if j >= WIDTH {
                            best = best.max(last[j - WIDTH]);
                        }
                        if j + WIDTH < N {
                            best = best.max(last[j + WIDTH]);
                        }
                        if j % WIDTH != 0 {
                            best = best.max(last[j - 1]);
                        }
                        if j % WIDTH + 1 < WIDTH {
                            best = best.max(last[j + 1]);
                        }
                        power[j] = best.saturating_sub(1);
                    }
                    if power == last {
                        break;
                    }
                }
                for j in 0..N {
                    let actual = BlockState(sim.state_id(at(j, 1)).try_into().unwrap()).get(POWER);
                    let expected = dust[j].then_some(power[j]);
                    if actual != expected {
                        return Err(format!("cell {j} expected {expected:?}, got {actual:?}"));
                    }
                }
            }
            Ok(())
        },
    );
}

pub(super) fn open(dir: &Path) -> Game {
    use crate::{
        config::{Config, LevelType},
        entity::mob::MobRegistry,
        game::entity_chunks::tests::open_config,
    };
    let config = Config {
        world: dir.to_owned(),
        level_type: LevelType::Flat,
        seed: Some(42),
        online_mode: false,
        initial_enabled_packs: vec!["vanilla".into(), crate::packs::WIRES.into()],
        ..Config::default()
    };
    open_config(config, MobRegistry::vanilla())
}

#[test]
fn wire_updates_are_collected_only_for_subscribers() {
    use crate::world::DebugUpdate;
    use glowberry_protocol::packets::play::DebugWire;
    let dir = tempfile::tempdir().unwrap();
    let mut game = open(dir.path());
    load(&mut game, ChunkPos { x: 0, z: 0 });
    let plots = parse(
        "case sample 80 2 -2 3\n0 2 -1 4 5 -1 4 stone\n0 place 3 0 4 5 0 4 redstone_wire\n1 2 0 4 redstone_block\n2 2 0 4 air\n",
    );
    let plot = &plots[0];
    for action in &plot.actions {
        if action.tick == 2 {
            assert!(game.world.debug_events.is_none());
            game.world
                .debug_events
                .get_or_insert_with(Default::default)
                .subscriptions
                .wires = true;
        }
        apply(&mut game, plot, action);
    }
    let queue = game.world.debug_events.as_ref().unwrap();
    assert_eq!(queue.pending.len(), 3);
    for (x, event) in (3..=5).zip(&queue.pending) {
        assert!(matches!(event,DebugUpdate::Wire(DebugWire(at,12)) if *at==BlockPos::new(x,80,4)));
    }
    game.shutdown();
}
