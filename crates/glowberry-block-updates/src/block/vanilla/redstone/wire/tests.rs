use super::*;
use crate::block::{Blocks, Bounds, Changes};
use glowberry_data::property::{Direction::*, FACING, POWERED};
use std::cell::RefCell;

const WIRE: BlockPos = BlockPos::new(0, 0, 0);
const BASE: BlockPos = BlockPos::new(0, -1, 0);
const ORDER: [Direction; 6] = [Down, Up, North, South, West, East];

struct Trace<'a, W>(&'a W, &'a RefCell<Vec<BlockPos>>);

impl<W: Host> Blocks<W> for Trace<'_, W> {
    fn block(&self, pos: BlockPos) -> BlockState {
        self.1.borrow_mut().push(pos);
        self.0.block(pos)
    }

    fn set_block(&mut self, _: BlockPos, _: BlockState) -> Option<BlockState> {
        unreachable!("a power query cannot write blocks")
    }
}

// Read each step afresh and ask the registered power callbacks directly.
// This keeps the reference independent of both optimised power walks.
fn uncached(level: &BlockWorld<'_, impl Host>) -> u8 {
    let mut best = 0;
    for direction in ORDER {
        let at = relative(WIRE, direction);
        let state = level.block(at);
        if !is_wire(state) {
            let power = level.behaviour(state).power;
            best = best.max(power(level, at, state, direction.opposite()));
        }
        if state.data().conducts_redstone() {
            for face in ORDER {
                let source = relative(at, face);
                let input = level.block(source);
                if !is_wire(input) {
                    let strong = level.behaviour(input).strong_power;
                    best = best.max(strong(level, source, input, face.opposite()));
                }
            }
        }
    }
    let covered = level.block(relative(WIRE, Up)).data().conducts_redstone();
    for side in SIDES {
        let at = relative(WIRE, side);
        let beside = level.block(at);
        best = best.max(wire_power(beside).saturating_sub(1));
        let step = match beside.data().conducts_redstone() {
            true if covered => continue,
            true => Up,
            false => Down,
        };
        let dust = level.block(relative(at, step));
        best = best.max(wire_power(dust).saturating_sub(1));
    }
    best
}

fn check(blocks: &[(BlockPos, BlockState)]) -> (u8, Vec<BlockPos>) {
    let mut grid = crate::sim::test_grid(Bounds {
        min: BlockPos::new(-2, -2, -2),
        max: BlockPos::new(2, 2, 2),
    });
    // A wire must never feed its own previous level back through its support.
    grid.set_block(WIRE, block::REDSTONE_WIRE.with(POWER, 15).unwrap())
        .unwrap();
    for &(pos, state) in blocks {
        grid.set_block(pos, state).unwrap();
    }
    let reads = RefCell::default();
    let mut trace = Trace(&grid, &reads);
    let mut changes = Changes::default();
    let level = BlockWorld::new(&mut trace, grid.block_rules(), &mut changes);
    let actual = target_power(&level, WIRE, level.block(BASE));
    let order = reads.take();
    assert_eq!(actual, uncached(&level), "{blocks:?}");
    (actual, order)
}

#[test]
fn wire_steps_match_fresh_reads() {
    let dust = |power| block::REDSTONE_WIRE.with(POWER, power).unwrap();
    for base in [
        block::STONE,
        block::GLASS,
        block::TARGET.with(POWER, 8).unwrap(),
    ] {
        for cover in [block::AIR, block::STONE] {
            for side in SIDES {
                let at = relative(WIRE, side);
                for neighbour in [block::AIR, block::STONE, dust(15)] {
                    check(&[
                        (BASE, base),
                        (relative(WIRE, Up), cover),
                        (at, neighbour),
                        (relative(at, Up), dust(10)),
                        (relative(at, Down), dust(14)),
                    ]);
                }
            }
        }
    }
}

#[test]
fn wire_needs_strong_power_to_pass_through_a_conductor() {
    let weak = block::TARGET.with(POWER, 15).unwrap();
    let strong = block::REDSTONE_TORCH;
    for (base, source, expected) in [
        (block::STONE, weak, 0),
        (block::GLASS, strong, 0),
        (block::STONE, strong, 15),
    ] {
        let (power, _) = check(&[(BASE, base), (relative(BASE, Down), source)]);
        assert_eq!(power, expected, "{base:?} over {source:?}");
    }
}

#[test]
fn wire_stops_at_the_first_full_power_source_in_order() {
    let around = ORDER.map(|dir| relative(WIRE, dir));
    let below = ORDER.map(|dir| relative(BASE, dir));
    for (i, direction) in ORDER.into_iter().enumerate() {
        let source = block::OBSERVER
            .with(FACING, direction)
            .unwrap()
            .with(POWERED, true)
            .unwrap();
        let mut expected = vec![BASE];
        if direction != Down {
            expected.extend(below);
            expected.extend_from_slice(&around[1..=i]);
        }
        let blocks = [(BASE, block::STONE), (around[i], source)];
        assert_eq!(check(&blocks), (15, expected), "direct {direction:?}");

        // Above the base is the wire itself, ignored as a strong power source.
        if direction == Up {
            continue;
        }
        let mut expected = vec![BASE];
        expected.extend_from_slice(&below[..=i]);
        let blocks = [(BASE, block::STONE), (below[i], source)];
        assert_eq!(check(&blocks), (15, expected), "through base {direction:?}");
    }
}
