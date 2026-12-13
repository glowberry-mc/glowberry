//! Replay tools/farm-probe's tree plots. Nothing outside the fixture is
//! populated, so unexpected writes anywhere also fail the comparison.

use std::collections::HashMap;

use super::*;
use crate::block::{Blocks, Changes, Rules};

const P: BlockPos = BlockPos::new(8, 80, 8);

#[derive(Clone)]
struct Field {
    ground: BlockState,
    light: [u8; 2],
    cells: HashMap<BlockPos, BlockState>,
}

impl Field {
    fn new(ground: BlockState) -> Self {
        Self {
            ground,
            light: [15; 2],
            cells: HashMap::new(),
        }
    }

    fn blank(&self, pos: BlockPos) -> BlockState {
        if pos.y == P.y - 1 && (pos.x - P.x).abs() <= 12 && (pos.z - P.z).abs() <= 12 {
            self.ground
        } else {
            block::AIR
        }
    }

    fn load(&mut self, cells: &[&str]) {
        for cell in cells {
            let mut fields = cell.split(',');
            let [x, y, z] = std::array::from_fn(|_| fields.next().unwrap().parse().unwrap());
            self.set_block(offset(P, x, y, z), state(fields.next().unwrap()));
        }
    }
}

impl Blocks for Field {
    fn block(&self, pos: BlockPos) -> BlockState {
        self.cells
            .get(&pos)
            .copied()
            .unwrap_or_else(|| self.blank(pos))
    }

    fn brightness(&self, pos: BlockPos) -> u8 {
        self.light[usize::from(pos.y > P.y)]
    }

    fn set_block(&mut self, pos: BlockPos, state: BlockState) -> Option<BlockState> {
        let old = self.block(pos);
        if state == self.blank(pos) {
            self.cells.remove(&pos);
        } else {
            self.cells.insert(pos, state);
        }
        Some(old)
    }
}

fn state(text: &str) -> BlockState {
    BlockState(text.parse().unwrap())
}

#[test]
fn matches_vanilla_tree_trace() {
    let Some(path) = std::env::var_os("GLOWBERRY_TREE_TRACE") else {
        return;
    };
    let trace = std::fs::read_to_string(path).unwrap();
    let mut lines = trace.lines();
    assert_eq!(lines.next_back(), Some("end"), "incomplete tree trace");
    let rules = Rules::vanilla();
    let mut random = Rng::seeded(43);
    for line in lines {
        let f: Vec<_> = line.split_whitespace().collect();
        match f[0] {
            "roll" => rolls(&rules, &mut random, &f, line),
            "spread" => mushroom_ticks(&rules, &f),
            "grow" => shape(&rules, &f),
            _ => panic!("unknown case {line}"),
        }
    }
}

fn rolls(rules: &Rules, random: &mut Rng, f: &[&str], line: &str) {
    let plant = state(f[1]);
    let mut field = Field::new(state(f[2]));
    field.light = [f[4].parse().unwrap(), f[5].parse().unwrap()];
    field.set_block(P, plant);
    field.set_block(offset(P, 0, 1, 0), state(f[3]));
    let mut changes = Changes::default();
    let mut level = BlockWorld::new(&mut field, rules, &mut changes);
    assert_eq!(survives(&level, P, plant), f[6] == "true", "{line}");
    let chance = meal_chance(&level, P, plant);
    assert_eq!(chance.is_some(), f[7] == "true", "{line}");
    let n: u32 = f[8].parse().unwrap();
    let mut doses = 0;
    let mut ticks = 0;
    let mut next = plant;
    let tick = plant.data().takes_random_ticks() && !plant.block().name().ends_with("_mushroom");
    for _ in 0..n {
        if chance.is_some_and(|p| random.next_f32() < p) {
            doses += 1;
        }
        if tick {
            (level.behaviour(plant).random_tick)(&mut level, P, plant, random);
            if level.block(P) != plant {
                ticks += 1;
                next = level.block(P);
                level.blocks_mut().set_block(P, plant);
            }
        }
    }
    println!("{line} -> {doses} {ticks} {}", next.id());
    assert_eq!(next, state(f[11]), "{line}");
    for (expected, actual) in [(f[9], doses), (f[10], ticks)] {
        let count: u32 = expected.parse().unwrap();
        let p = f64::from(count) / f64::from(n);
        let tolerance = 5.0 * (2.0 * f64::from(n) * p * (1.0 - p)).sqrt();
        assert!(
            f64::from(count.abs_diff(actual)) <= tolerance,
            "{line} got {actual}"
        );
    }
}

fn mushroom_ticks(rules: &Rules, f: &[&str]) {
    let plant = state(f[1]);
    let mut field = Field::new(state(f[2]));
    field.light = [f[4].parse().unwrap(); 2];
    let neighbours = f[3].parse().unwrap();
    for i in 0..=neighbours {
        field.set_block(offset(P, i, 0, 0), plant);
    }
    let initial = field.cells.clone();
    let mut changes = Changes::default();
    let mut expected = f[6..].iter();
    for seed in 0..f[5].parse().unwrap() {
        let mut level = BlockWorld::new(&mut field, rules, &mut changes);
        spread(&mut level, P, plant, seed);
        if let Some(&pos) = field.cells.keys().find(|p| !initial.contains_key(p)) {
            let result = format!("{seed},{},{}", pos.x - P.x, pos.z - P.z);
            assert_eq!(
                expected.next().copied(),
                Some(result.as_str()),
                "{:?}",
                &f[..6]
            );
            assert_eq!(pos.y, P.y);
            assert_eq!(field.set_block(pos, block::AIR), Some(plant));
        }
        assert_eq!(field.cells, initial, "seed {seed}");
    }
    assert_eq!(expected.next(), None);
    println!("{:?} -> {} new mushrooms", &f[..6], f.len() - 6);
}

fn shape(rules: &Rules, f: &[&str]) {
    let split = f.iter().position(|&v| v == "|").unwrap();
    let mut field = Field::new(state(f[2]));
    field.load(&f[4..split]);
    let mut expected = field.clone();
    expected.load(&f[split + 1..]);
    let mut changes = Changes::default();
    let mut level = BlockWorld::new(&mut field, rules, &mut changes);
    let plant = level.block(P);
    if meal_chance(&level, P, plant).is_some() {
        advance(&mut level, P, plant, f[1].parse().unwrap());
    }
    for &pos in expected.cells.keys().chain(field.cells.keys()) {
        assert_eq!(
            field.block(pos),
            expected.block(pos),
            "{:?} at {pos:?}",
            &f[..split]
        );
    }
}
