//! Sculk catalysts: the charge they hold and which one takes in a death.

use super::{
    World,
    chunk::ChunkPos,
    vibrations::{centre, within},
};
use crate::{block::Rules, block_entity::BlockEntityData};
use glowberry_data::BlockId;
use glowberry_features::{
    block::Direction,
    sculk::{Charge, MOST},
};
use glowberry_nbt::{Compound, Tag};
use glowberry_protocol::packets::block::BlockPos;
use std::collections::HashMap;

pub(crate) const ID: &str = "minecraft:sculk_catalyst";
/// How far off a catalyst takes in a death.
pub(super) const REACH: u8 = 8;
/// The most charges one catalyst keeps going.
const CROWD: usize = 32;
/// A save can't put a charge further out than any world goes, nor have one
/// wait for longer than a minute. A live one waits a tick.
const EDGE: [u32; 3] = [30_000_000, 2048, 30_000_000];
const LONGEST_WAIT: i32 = 1200;

/// What the block keeps. One at rest needs no allocation.
#[derive(Clone, Debug, Default)]
pub struct Catalyst(Option<Box<Held>>);

#[derive(Clone, Debug, Default)]
struct Held {
    extra: Compound,
    charges: Vec<Charge>,
}

impl Catalyst {
    pub fn extra(&self) -> Option<&Compound> {
        self.0.as_ref().map(|held| &held.extra)
    }

    pub fn charges(&self) -> &[Charge] {
        self.0.as_ref().map_or(&[], |held| &held.charges)
    }

    pub(crate) fn take(&mut self) -> Vec<Charge> {
        self.0
            .as_mut()
            .map(|held| std::mem::take(&mut held.charges))
            .unwrap_or_default()
    }

    pub(crate) fn keep(&mut self, charges: Vec<Charge>) {
        if charges.is_empty() && self.extra().is_none_or(Compound::is_empty) {
            self.0 = None;
        } else {
            self.0.get_or_insert_default().charges = charges;
        }
    }

    /// Whatever doesn't fit is lost.
    fn feed(&mut self, charge: Charge) {
        let held = self.0.get_or_insert_default();
        if held.charges.len() < CROWD {
            held.charges.push(charge);
        }
    }

    pub fn load(mut data: Compound) -> Self {
        let charges = data
            .list("cursors")
            .unwrap_or_default()
            .iter()
            .filter_map(|tag| read(tag.as_compound()?))
            .take(CROWD)
            .collect();
        for key in ["id", "x", "y", "z", "keepPacked", "cursors"] {
            data.remove(key);
        }
        if data.compound("components").is_some_and(Compound::is_empty) {
            data.remove("components");
        }
        let mut catalyst = Self::default();
        if !data.is_empty() {
            catalyst.0.get_or_insert_default().extra = data;
        }
        catalyst.keep(charges);
        catalyst
    }

    pub fn save(&self, mut data: Compound) -> Compound {
        data.insert("components", Compound::new());
        for (key, value) in self.extra().into_iter().flat_map(Compound::iter) {
            data.insert(key, value.clone());
        }
        let cursors = self
            .charges()
            .iter()
            .map(|charge| Tag::compound(write(charge)));
        data.with("cursors", Tag::list(cursors.collect::<Vec<_>>()))
    }
}

fn read(data: &Compound) -> Option<Charge> {
    let &[x, y, z] = data.int_array("pos")? else {
        return None;
    };
    if [x, y, z]
        .into_iter()
        .zip(EDGE)
        .any(|(v, edge)| v.unsigned_abs() > edge)
    {
        return None;
    }
    let amount = data.int("charge").filter(|n| (1..=MOST).contains(n))?;
    let mut charge = Charge::new([x, y, z], amount);
    charge.wait = data.int("update_delay").unwrap_or(0).clamp(0, LONGEST_WAIT);
    charge.grace = data.int("decay_delay").unwrap_or(1).clamp(0, 1);
    charge.faces = data.list("facings").map(|names| {
        let named = |dir: &Direction| names.iter().any(|tag| tag.as_str() == Some(name(*dir)));
        (0..6)
            .filter(|&bit| named(&Direction::ALL[bit]))
            .fold(0, |faces, bit| faces | 1 << bit)
    });
    Some(charge)
}

fn write(charge: &Charge) -> Compound {
    let mut data = Compound::new()
        .with("pos", Tag::IntArray(charge.pos.into()))
        .with("charge", charge.amount);
    if charge.wait != 0 {
        data.insert("update_delay", charge.wait);
    }
    if charge.grace != 1 {
        data.insert("decay_delay", charge.grace);
    }
    if let Some(faces) = charge.faces {
        let names = (0..6)
            .filter(|bit| faces & 1 << bit != 0)
            .map(|bit| Tag::string(name(Direction::ALL[bit])));
        data.insert("facings", Tag::list(names.collect::<Vec<_>>()));
    }
    data
}

fn name(dir: Direction) -> &'static str {
    match dir {
        Direction::Down => "down",
        Direction::Up => "up",
        Direction::North => "north",
        Direction::South => "south",
        Direction::West => "west",
        Direction::East => "east",
    }
}

/// Where the catalysts of the loaded chunks are, and which was there before
/// which. Only a death looks here.
#[derive(Default)]
pub(super) struct Catalysts {
    places:
        HashMap<ChunkPos, Vec<(BlockPos, u32)>, std::hash::BuildHasherDefault<super::ChunkHasher>>,
    added: u32,
}

impl Catalysts {
    pub fn load(&mut self, rules: &Rules, pos: ChunkPos, chunk: &super::chunk::Chunk) {
        let mut found = smallvec::SmallVec::<[BlockPos; 4]>::new();
        for &kind in &rules.catalysts {
            chunk.block_positions(pos, kind, |at| found.push(at));
        }
        if found.len() < 2 {
            found.into_iter().for_each(|at| self.add(at));
            return;
        }
        for local in super::InventoryTicker::load_order(pos, chunk) {
            let at = local.world_pos(pos);
            if found.contains(&at) {
                self.add(at);
            }
        }
    }

    fn add(&mut self, pos: BlockPos) {
        let here = self.places.entry(ChunkPos::of_block(pos)).or_default();
        here.push((pos, self.added));
        self.added += 1;
    }

    /// Orders the catalysts as they were loaded or placed.
    pub fn turn(&self, pos: BlockPos) -> Option<u32> {
        let here = self.places.get(&ChunkPos::of_block(pos))?;
        here.iter()
            .find(|&&(at, _)| at == pos)
            .map(|&(_, turn)| turn)
    }

    pub fn changed(&mut self, rules: &Rules, pos: BlockPos, old: BlockId, new: BlockId) {
        if rules.catalysts.contains(&old) {
            let key = ChunkPos::of_block(pos);
            if let Some(list) = self.places.get_mut(&key) {
                list.retain(|&(at, _)| at != pos);
                if list.is_empty() {
                    self.places.remove(&key);
                }
            }
        }
        if rules.catalysts.contains(&new) {
            self.add(pos);
        }
    }

    pub fn unload(&mut self, chunk: ChunkPos) {
        self.places.remove(&chunk);
    }
}

impl World {
    /// The catalyst that takes in a death: the nearest in reach.
    pub(crate) fn nearest_catalyst(&self, death: [f64; 3]) -> Option<BlockPos> {
        if self.catalysts.places.is_empty() {
            return None;
        }
        let [x, y, z] = death.map(|v| v.floor() as i32);
        let from = BlockPos::new(x, y, z);
        let reach = i32::from(REACH);
        let mut nearest = None;
        let mut best = f64::INFINITY;
        for cx in (x - reach) >> 4..=(x + reach) >> 4 {
            for cz in (z - reach) >> 4..=(z + reach) >> 4 {
                let here = self.catalysts.places.get(&ChunkPos { x: cx, z: cz });
                for &(pos, _) in here.into_iter().flatten() {
                    let off = centre(pos);
                    let away = (0..3).map(|i| (off[i] - death[i]).powi(2)).sum::<f64>();
                    if away < best && within(from, pos, REACH) {
                        best = away;
                        nearest = Some(pos);
                    }
                }
            }
        }
        nearest
    }

    /// Charges a catalyst with the experience of a death half a block below.
    pub(crate) fn charge_catalyst(&mut self, pos: BlockPos, death: [f64; 3], points: i32) {
        let [x, y, z] = [death[0], death[1] + 0.5, death[2]].map(|v| v.floor() as i32);
        // Older saves hold catalysts without one.
        if self.block_entity(pos).is_none() {
            self.set_block_entity(pos, BlockEntityData::Catalyst(Catalyst::default()));
        }
        let Some(BlockEntityData::Catalyst(catalyst)) =
            self.block_entity_mut(pos).map(|be| &mut be.data)
        else {
            return;
        };
        catalyst.feed(Charge::new([x, y, z], points.min(MOST)));
        self.wake_catalyst(pos);
    }

    pub(crate) fn sculk_charges(&self, pos: BlockPos) -> &[Charge] {
        match self.block_entity(pos).map(|be| &be.data) {
            Some(BlockEntityData::Catalyst(catalyst)) => catalyst.charges(),
            _ => &[],
        }
    }

    /// Lends out the charge a catalyst holds. [`Self::keep_charges`] puts back
    /// what is left of it.
    pub(crate) fn take_charges(&mut self, pos: BlockPos) -> Vec<Charge> {
        match self.block_entity_mut(pos).map(|be| &mut be.data) {
            Some(BlockEntityData::Catalyst(catalyst)) => catalyst.take(),
            _ => Vec::new(),
        }
    }

    pub(crate) fn keep_charges(&mut self, pos: BlockPos, charges: Vec<Charge>) {
        if let Some(BlockEntityData::Catalyst(catalyst)) =
            self.block_entity_mut(pos).map(|be| &mut be.data)
        {
            catalyst.keep(charges);
        }
    }
}
