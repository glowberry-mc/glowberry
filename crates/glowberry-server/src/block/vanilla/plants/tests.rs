//! Replay tools/farm-probe's growth plots. Nothing outside the fixture is
//! populated, so unexpected writes anywhere also fail the comparison.

use std::collections::{HashMap, HashSet};

use super::*;
use crate::block::{Blocks, Changes, Effect, Rules};

mod natural;
mod spread;

pub(super) const P: BlockPos = BlockPos::new(8, 80, 8);

#[derive(Clone)]
pub(super) struct Field {
    floor: i32,
    biome: u16,
    ground: BlockState,
    pub(super) light: [u8; 2],
    pub(super) darken: u8,
    pub(super) cells: HashMap<BlockPos, BlockState>,
}

impl Field {
    pub(super) fn new(ground: BlockState) -> Self {
        Self {
            ground,
            floor: P.y - 1,
            biome: 0,
            light: [15; 2],
            darken: 0,
            cells: HashMap::new(),
        }
    }

    fn blank(&self, pos: BlockPos) -> BlockState {
        if pos.y == self.floor && (pos.x - P.x).abs() <= 12 && (pos.z - P.z).abs() <= 12 {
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

impl Blocks<crate::world::World> for Field {
    fn biome(&self, _: [i32; 3]) -> u16 {
        self.biome
    }
    fn block(&self, pos: BlockPos) -> BlockState {
        self.cells
            .get(&pos)
            .copied()
            .unwrap_or_else(|| self.blank(pos))
    }

    fn brightness(&self, pos: BlockPos) -> u8 {
        self.light[usize::from(pos.y > P.y)]
    }

    fn ambient_brightness(&self, pos: BlockPos) -> u8 {
        self.brightness(pos).saturating_sub(self.darken)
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

pub(super) fn state(text: &str) -> BlockState {
    BlockState(text.parse().unwrap())
}

pub(super) fn compare(n: u32, count: u32, actual: u32, line: &str) {
    let p = f64::from(count) / f64::from(n);
    let tolerance = 5.0 * (2.0 * f64::from(n) * p * (1.0 - p)).sqrt();
    assert!(
        f64::from(count.abs_diff(actual)) <= tolerance,
        "{line} expected {count} of {n}, got {actual}"
    );
}

pub(super) fn shape(
    rules: &Rules,
    f: &[&str],
    biome: Option<u16>,
    grow: impl FnOnce(&mut BlockWorld<'_>, BlockState, i64) -> bool,
) {
    let split = f.iter().position(|&v| v == "|").unwrap();
    let mut field = Field::new(state(f[2]));
    if f[3] == "surface" {
        field.floor = P.y;
    }
    field.biome = biome.unwrap_or_default();
    field.load(&f[4 + usize::from(biome.is_some())..split]);
    let mut expected = field.clone();
    let mut sections = f[split + 1..].split(|&v| v == "|");
    expected.load(sections.next().unwrap());
    let mut changes = Changes::default();
    let mut level = BlockWorld::new(&mut field, rules, &mut changes);
    let plant = level.block(P);
    let accepted = grow(&mut level, plant, f[1].parse().unwrap());
    if biome.is_some() {
        let mut result = accepted.to_string();
        for effect in &level.effects {
            if let Effect::DropItem { stack, .. } = effect {
                assert_eq!(stack.count(), 1);
                result.push(',');
                result.push_str(stack.item().name());
            }
        }
        assert_eq!(result, f[4], "{:?}", &f[..split]);
    }
    if let Some(ticks) = sections.next() {
        // Live queues coalesce duplicate requests for the same block and position.
        let scheduled: HashSet<_> = level
            .effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::ScheduleTick { pos, block, .. } => Some((*pos, *block)),
                _ => None,
            })
            .collect();
        let mut pending = Field::new(block::AIR);
        pending.load(ticks);
        let wanted = pending
            .cells
            .into_iter()
            .map(|(pos, state)| (pos, state.block()))
            .collect();
        assert_eq!(scheduled, wanted, "{:?}", &f[..split]);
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
